//! My Hands: hands the user played, checked against the solve.
//!
//! The page reads a hand history, walks each hand down the Preflop Lab game
//! (`/api/preflop/node`, `/api/preflop/action-evs`) and, for a hand that saw
//! a flop with two players (three: `hands_three.rs`), sends the flop here as a
//! job: the spot (the two
//! ranges that reach the flop, the real pot and stacks, the real bet sizes
//! on the menus), the user's seat and cards, and what happened. A worker
//! solves each job's flop like a report solves a board and walks the hand
//! through it. At each of the user's decisions it keeps how often the range
//! takes each action, what the user's own cards do, and what each action is
//! worth to those cards when they play their best reply afterwards
//! (`Solver::exploit_view`): the gap to the best action is what the played
//! one gave up.
//!
//! Only solved play is read. An action the acting range takes under
//! `PLAYED` of the time starts a line nobody was trained on:
//! - the user's own such action is the mistake most worth pricing, so the
//!   job's solver (private to the job) makes every hand take it half the
//!   time, as WHY does (`Solver::play_sometimes`), and is solved on before
//!   the values are read (`aside: true`);
//! - after the other player's such action nothing is solved and nobody can
//!   say what range takes it, so the walk ends there (`cut`). The cut keeps
//!   the user's equity against the whole range the other player had before
//!   it (`eq`), for the pot odds of the user's answer.
//!
//! A session is two files in `saves/hands/`: `<name>.json`, a document the
//! page owns (the hands, the check before the flop, a `summary` for the
//! list), and `<name>.flops.json`, this worker's result per hand id. One run
//! at a time, and never beside a report: both want the graphics card.
//!
//! Two GTOpen programs can run from one folder (one for the desk, one behind
//! a tunnel for the phone). They share `saves/hands/` but each has its own
//! `HandsState`, so a running check says so in a small file beside the
//! sessions (`MARK_FILE`, rewritten every `MARK_EVERY`). The other program
//! answers `status` from it and passes STOP on through `STOP_FILE`: a page
//! shows the check, its progress and a working STOP whichever program it was
//! opened from. The mark is for showing only. What keeps two checks apart is
//! `RunLock`, a lock of the operating system on `LOCK_FILE` that a program
//! takes before it starts a worker and holds until the worker has ended:
//! two programs asked at the same moment cannot both get it.

use std::collections::BTreeMap;

use solver::reasons::PLAYED;

use super::*;

#[path = "hands_answer.rs"]
mod answer;
#[path = "hands_three.rs"]
mod three;

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
pub(crate) struct HandsStatus {
    running: bool,
    name: String,
    done: usize,
    total: usize,
    /// The id of the hand being solved.
    hand: String,
    seconds: f64,
    error: String,
    /// "sizing" while the flops are sized up for the quickest-first order
    /// (`done` then counts the flops sized), else empty.
    #[serde(default)]
    phase: String,
    /// Flops left out so far: too big for the graphics card (`gpu_only`).
    #[serde(default)]
    left: usize,
    /// The share of the run's work that is done, by the flops' sizes (0 when
    /// they were not sized): a better clock than flops counted, since the
    /// quickest-first order keeps the long ones for the end.
    #[serde(default)]
    work: f64,
    /// How close the flop on the solver is by now (% of the pot), and about how
    /// many seconds it still takes (`FlopClock`). None while nobody can say.
    #[serde(default)]
    flop_pct: Option<f64>,
    #[serde(default)]
    flop_left: Option<f64>,
    /// How close it is to get: it ends there.
    #[serde(default)]
    flop_goal: Option<f64>,
}

/// Follows the accuracy checks of the flop on the solver, to say how close it
/// is and about when it will be done. It only looks on: no solve goes by it.
struct FlopClock {
    goal: f64,
    run: time_left::Run,
    checks: Vec<time_left::Check>,
}

impl FlopClock {
    /// For a flop of three players or of two, as `check` solves it.
    fn of(check: &Check, three: bool, stop: &Arc<AtomicBool>) -> FlopClock {
        let (target, every) = match three {
            true => (three::target(check), POSTFLOP_EVERY),
            // (as `report_solve_cpu` and `gpu_run_loop` check)
            false => (check.target, 20),
        };
        FlopClock {
            goal: target,
            run: time_left::Run::new(target, check.max_iterations, every, stop).flop(!three),
            checks: Vec::new(),
        }
    }

    /// An accuracy check: after this many rounds it is this far off.
    fn saw(&mut self, round: u32, pct: f64) {
        if self.checks.last().is_some_and(|last| round <= last.0) {
            // the card gave up, and the processor began again
            self.checks.clear();
        }
        self.checks.push((round, pct, std::time::Instant::now()));
    }

    /// `flop_pct` and `flop_left` of the status.
    fn now(&self) -> (Option<f64>, Option<f64>) {
        let Some(&(round, pct, at)) = self.checks.last() else {
            return (None, None);
        };
        // (worked out for the moment of that check)
        let left = self.run.left(round, None, self.checks.iter().copied());
        let left = left.map(|left| (left - at.elapsed().as_secs_f64()).max(0.0));
        (Some(pct), left)
    }
}

#[derive(Default)]
pub(crate) struct HandsState {
    status: Mutex<HandsStatus>,
    /// Of the flop on the solver.
    clock: Mutex<Option<FlopClock>>,
    stop: Arc<AtomicBool>,
}

impl HandsState {
    /// The check as the page and another program get to read it.
    fn told(&self) -> HandsStatus {
        let mut st = lock_unpoisoned(&self.status).clone();
        if st.running {
            let clock = lock_unpoisoned(&self.clock);
            (st.flop_pct, st.flop_left) = clock.as_ref().map_or((None, None), FlopClock::now);
            st.flop_goal = clock.as_ref().map(|c| c.goal);
        }
        st
    }

    pub(crate) fn running(&self) -> bool {
        lock_unpoisoned(&self.status).running
    }

    pub(crate) fn with_running<R>(&self, f: impl FnOnce(bool) -> R) -> R {
        let st = lock_unpoisoned(&self.status);
        f(st.running)
    }

    #[cfg(test)]
    pub(crate) fn set_running_for_test(&self, running: bool) {
        lock_unpoisoned(&self.status).running = running;
    }
}

#[derive(Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
enum Step {
    /// `who`: 0 the player first to act after the flop, 1 the other.
    /// `action`: fold, check, call, bet or raise; `to` is the total the
    /// player has put in on this street after a bet or raise.
    Action {
        who: usize,
        action: String,
        #[serde(default)]
        to: f64,
    },
    Card {
        card: String,
    },
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct HandJob {
    id: String,
    spot: SpotRequest,
    /// The user's seat: 0 first to act after the flop, 1 last.
    hero: usize,
    /// The user's two cards, e.g. "AsQd".
    combo: String,
    steps: Vec<Step>,
    /// The Preflop Lab export the spot was built from, untouched (the spot
    /// itself has the hand's real pot and stacks, and may hold the user's
    /// cards as an extra). Only SHARE SOLVES reads it; the check does not.
    #[serde(default)]
    lab: Option<share::LabRef>,
    /// Also answer the decision the check leaves out because the solve hardly
    /// ever makes the other player's bet before it (`answer`).
    #[serde(default)]
    answer: bool,
}

/// A hand to check: its flop has two players or three.
#[derive(Clone)]
enum Job {
    Two(Box<HandJob>),
    Three(Box<three::Job3>),
}

impl<'de> Deserialize<'de> for Job {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Job, D::Error> {
        // (read by hand: an untagged enum does not say what is wrong in it)
        let job = serde_json::Value::deserialize(d)?;
        if job.get("three").is_some() {
            serde_json::from_value(job).map(Job::Three)
        } else {
            serde_json::from_value(job).map(Job::Two)
        }
        .map_err(serde::de::Error::custom)
    }
}

impl Job {
    fn id(&self) -> &String {
        match self {
            Job::Two(job) => &job.id,
            Job::Three(job) => &job.id,
        }
    }

    fn check(&self) -> Result<(), String> {
        match self {
            Job::Two(job) => check_job(job),
            Job::Three(job) => job.check().map_err(|e| format!("hand {}: {e}", job.id)),
        }
    }

    /// How much the solve needs (`size_up`).
    fn size(&self, cap_mb: f64, card_mb: Option<f64>) -> f64 {
        let spot = match self {
            Job::Two(job) => &job.spot,
            Job::Three(job) => return job.cost(cap_mb, card_mb),
        };
        spot.to_spot_config()
            .and_then(|cfg| {
                let cap = node_budget(cap_mb, &cfg, Storage::Compressed);
                Spot::new_with_limit(cfg, Some(cap))
            })
            .map_or(0.0, |spot| spot.vram_estimate_bytes() as f64 / 1e6)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RunRequest {
    name: String,
    jobs: Vec<Job>,
    #[serde(default = "dflt_iters")]
    max_iterations: u32,
    /// Accuracy each flop is solved to, % of the pot.
    #[serde(default = "dflt_target")]
    target: f64,
    /// The order the flops are solved in.
    #[serde(default)]
    order: Order,
    /// Never solve on the processor: a flop too big for the graphics card is
    /// left out, and the run ends when the card cannot be used at all.
    #[serde(default)]
    gpu_only: bool,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
enum Order {
    /// As the page sent them: the order of the file.
    #[default]
    File,
    /// Smallest solve first, by the size each flop's tree needs.
    Quickest,
}
fn dflt_iters() -> u32 {
    600
}
fn dflt_target() -> f64 {
    0.3
}

const MAX_JOBS: usize = 5000;
/// Rounds and accuracy of the solve-on after the user's own unsolved action,
/// as WHY's private copy uses them (`why.rs`).
const ASIDE_ROUNDS: (u32, u32) = (200, 1000);
const ASIDE_TARGET: (f64, f64) = (0.03, 0.2);

fn hands_dir() -> std::path::PathBuf {
    std::path::PathBuf::from("saves/hands")
}

/// The session's document path; the results sit beside it.
fn doc_path(name: &str) -> Result<std::path::PathBuf, String> {
    let clean: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ' || *c == '-' || *c == '_')
        .collect();
    let clean = clean.trim();
    if clean.is_empty() {
        return Err("give the session a name".into());
    }
    if clean.chars().count() > 80 {
        return Err("the session name is too long (80 characters at most)".into());
    }
    named_file(hands_dir(), clean, "json")
}

fn flops_path(doc: &std::path::Path) -> std::path::PathBuf {
    doc.with_extension("flops.json")
}

/// The user's own tags and notes on a session's hands. A file of its own: the
/// page writes a session's document back whole, and a page that was open for
/// long would take away what another window (a phone) had marked since.
fn notes_path(doc: &std::path::Path) -> std::path::PathBuf {
    doc.with_extension("notes.json")
}

/// Writes a file whole or not at all: into one beside it that then takes its
/// place. Every write has one of its own. Two windows may save a session at the
/// same moment, and in one file the end of the longer text stood behind the
/// shorter one: nobody could read the session after that.
pub(crate) fn write_whole(path: &std::path::Path, text: &str) -> Result<(), String> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // (another GTOpen program may write in this folder too)
    let nth = NEXT.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp{}-{nth}", std::process::id()));
    std::fs::write(&tmp, text)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            e.to_string()
        })
}

pub(crate) fn write_atomic(path: &std::path::Path, v: &serde_json::Value) -> Result<(), String> {
    write_whole(path, &serde_json::to_string(v).map_err(|e| e.to_string())?)
}

pub(crate) fn read_json(path: &std::path::Path) -> Option<serde_json::Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// The results kept for a session, by hand id.
fn read_results(doc: &std::path::Path) -> BTreeMap<String, serde_json::Value> {
    read_json(&flops_path(doc))
        .and_then(|v| serde_json::from_value(v["results"].clone()).ok())
        .unwrap_or_default()
}

/// Keeps a hand's new result. A hand that was checked before keeps that
/// check until another one succeeds: solving its flop again (the WHY button
/// under it) can fail or be left out for want of room on the card, and that
/// must not cost the user what they had. The failure goes beside the kept
/// check as `refresh_failed` (`error`, and `left` as in a result of its own),
/// which the next result that succeeds takes away. True when the earlier
/// check was kept.
fn keep_result(
    results: &mut BTreeMap<String, serde_json::Value>,
    id: &str,
    result: serde_json::Value,
) -> bool {
    if result["ok"] != true {
        if let Some(checked) = results.get_mut(id).filter(|r| r["ok"] == true) {
            let mut failed = result;
            if let Some(f) = failed.as_object_mut() {
                f.remove("ok");
            }
            checked["refresh_failed"] = failed;
            return true;
        }
    }
    results.insert(id.to_string(), result);
    false
}

// ------------------------------------------------------- tags and notes --

/// The longest note, in characters; the page's box takes no more (`NOTE_MAX`
/// in web/js/hand_mark.js).
const NOTE_MAX: usize = 2000;

/// The user's own tag (a color's name; the page knows which there are) and
/// note on a hand, each empty when there is none.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct HandNote {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    tag: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    note: String,
}

/// One change at a time: a change reads the file, changes one hand in it and
/// writes it back, and two windows may do that at the same moment.
static NOTES: Mutex<()> = Mutex::new(());

/// A session's tags and notes by hand id. A file that is there and cannot be
/// read is an error, so that a change never writes over it.
fn read_notes(doc: &std::path::Path) -> Result<BTreeMap<String, HandNote>, String> {
    match std::fs::read_to_string(notes_path(doc)) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|e| format!("the notes of this session cannot be read: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
        Err(e) => Err(format!("the notes of this session cannot be read: {e}")),
    }
}

/// Changes one hand's tag, its note or both (`None` leaves a part as it is)
/// and returns what the hand has now.
fn change_note(
    doc: &std::path::Path,
    id: &str,
    tag: Option<String>,
    note: Option<String>,
) -> Result<HandNote, String> {
    let _one = lock_unpoisoned(&NOTES);
    let mut all = read_notes(doc)?;
    let mut now = all.remove(id).unwrap_or_default();
    if let Some(tag) = tag {
        now.tag = tag;
    }
    if let Some(note) = note {
        now.note = if note.trim().is_empty() {
            String::new()
        } else {
            note.chars().take(NOTE_MAX).collect()
        };
    }
    if now != HandNote::default() {
        all.insert(id.to_string(), now.clone());
    }
    let all = serde_json::to_value(&all).map_err(|e| e.to_string())?;
    write_atomic(&notes_path(doc), &all)?;
    Ok(now)
}

// ------------------------------------------------- two programs, one folder --

/// What a running check writes about itself, for another GTOpen program on
/// the same folder. Not `*.json`: the session list passes over it.
const MARK_FILE: &str = "checking.now";
/// STOP pressed in the program that is not running the check.
const STOP_FILE: &str = "checking.stop";
const MARK_EVERY: std::time::Duration = std::time::Duration::from_secs(2);
/// A mark this old is a program that ended without taking it away.
const MARK_STALE_MS: u64 = 10_000;

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn mark_of(pid: u32, at_ms: u64, status: &HandsStatus) -> serde_json::Value {
    serde_json::json!({ "pid": pid, "at": at_ms, "status": status })
}

/// The check a mark tells of, unless it is this program's own, too old, or
/// of a check that has ended.
fn read_mark(mark: &serde_json::Value, own_pid: u32, now_ms: u64) -> Option<HandsStatus> {
    if mark["pid"].as_u64()? == u64::from(own_pid) {
        return None;
    }
    if now_ms.saturating_sub(mark["at"].as_u64()?) > MARK_STALE_MS {
        return None;
    }
    let status: HandsStatus = serde_json::from_value(mark["status"].clone()).ok()?;
    status.running.then_some(status)
}

/// The check another GTOpen program is running on the sessions in `dir`.
fn elsewhere_in(dir: &std::path::Path) -> Option<HandsStatus> {
    let path = dir.join(MARK_FILE);
    if !path.exists() {
        return None;
    }
    // the file is replaced every two seconds: a read that lands on that
    // moment is tried once more
    let mark = read_json(&path).or_else(|| {
        std::thread::sleep(std::time::Duration::from_millis(30));
        read_json(&path)
    })?;
    read_mark(&mark, std::process::id(), now_ms())
}

/// The check that is running, here or in another program on this folder.
fn busy(state: &AppState) -> Option<HandsStatus> {
    let own = lock_unpoisoned(&state.hands.status).clone();
    if own.running {
        return Some(own);
    }
    elsewhere_in(&hands_dir())
}

/// True while hands are being checked, by this program or by another one on
/// this folder (SHARE SOLVES keeps off the card meanwhile).
pub(crate) fn checking(state: &AppState) -> bool {
    busy(state).is_some()
}

/// While this program's check runs: keep the mark fresh and hear a STOP
/// pressed in the other program. Takes the mark away when `on` goes false.
fn keep_mark(app: Arc<AppState>, on: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let dir = hands_dir();
        while on.load(Ordering::Relaxed) {
            let status = app.hands.told();
            let _ = write_atomic(
                &dir.join(MARK_FILE),
                &mark_of(std::process::id(), now_ms(), &status),
            );
            if std::fs::remove_file(dir.join(STOP_FILE)).is_ok() {
                app.hands.stop.store(true, Ordering::Relaxed);
            }
            // in short steps, so the end of a run does not wait for the mark
            let until = std::time::Instant::now() + MARK_EVERY;
            while on.load(Ordering::Relaxed) && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
        let _ = std::fs::remove_file(dir.join(MARK_FILE));
    })
}

/// The file a running check holds locked. It stays in the folder between
/// checks and holds nothing: only the lock on it counts. Not `*.json`.
const LOCK_FILE: &str = "checking.lock";

/// The one check allowed on the sessions of a folder, across every GTOpen
/// program that runs from it. The mark (`MARK_FILE`) cannot do this: a
/// program reads it and then writes its own, and two programs asked at the
/// same moment both read "nobody" and both start, each then writing the
/// whole results file of the session over the other's.
///
/// The lock is the operating system's, on an open file, so it is taken or
/// refused in one step and it ends with the program however the program
/// ends: a crash or a kill leaves no lock behind to clear. Dropping this
/// gives it back.
struct RunLock(#[allow(dead_code)] std::fs::File);

/// Takes the folder's lock, or `None` while another check holds it (in this
/// program or any other).
fn claim_in(dir: &std::path::Path) -> std::io::Result<Option<RunLock>> {
    let file = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(RunLock(file))),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

// ------------------------------------------------------------- the walk --

/// The tree's action for what the player really did, or why there is none.
/// A bet or raise takes the tree's nearest size; one that puts the player
/// all-in takes the tree's largest.
fn pick_action(
    actions: &[solver::query::ActionView],
    action: &str,
    to: f64,
) -> Result<usize, String> {
    let of = |kind: &str| actions.iter().position(|a| a.kind == kind);
    match action {
        "fold" => of("fold").ok_or_else(|| "a fold where nothing is bet".to_string()),
        "check" => of("check").ok_or_else(|| "a check where a bet is faced".to_string()),
        "call" => of("call").ok_or_else(|| "a call where nothing is bet".to_string()),
        "bet" | "raise" => {
            let mut best: Option<(usize, f64)> = None;
            for (i, a) in actions.iter().enumerate() {
                if a.kind == "bet" || a.kind == "raise" {
                    let d = (a.amount - to).abs();
                    if best.is_none_or(|(_, b)| d < b) {
                        best = Some((i, d));
                    }
                }
            }
            best.map(|(i, _)| i)
                .ok_or_else(|| "a bet or raise the tree has no room for".to_string())
        }
        other => Err(format!("unknown action {other:?}")),
    }
}

/// How often the acting range takes each action (weighted by reach).
pub(crate) fn range_freqs(view: &solver::query::NodeView) -> Vec<f64> {
    let na = view.actions.len();
    let Some(actor) = view.player else {
        return vec![0.0; na];
    };
    let (mut sums, mut total) = (vec![0f64; na], 0f64);
    for h in &view.players[actor as usize].hands {
        if let Some(st) = &h.strategy {
            total += h.reach as f64;
            for a in 0..na {
                sums[a] += st[a] as f64 * h.reach as f64;
            }
        }
    }
    sums.iter()
        .map(|s| if total > 1e-12 { s / total } else { 0.0 })
        .collect()
}

pub(crate) fn same_combo(h: (u8, u8), want: (u8, u8)) -> bool {
    (h.0 == want.0 && h.1 == want.1) || (h.0 == want.1 && h.1 == want.0)
}

/// What the played action gave up: the best solved action's value less its
/// own. Another action the range hardly takes is not solved, so it cannot be
/// "the best"; a fold has no line after it so it is always solved, and the
/// played one always counts (it was solved on if need be).
fn loss_of(
    evs: &[Option<f32>],
    freqs: &[f64],
    actions: &[solver::query::ActionView],
    chosen: usize,
) -> Option<f64> {
    let mine = evs.get(chosen).copied().flatten()? as f64;
    let best = evs
        .iter()
        .enumerate()
        .filter(|(a, _)| {
            *a == chosen
                || actions.get(*a).is_some_and(|act| act.kind == "fold")
                || freqs.get(*a).is_some_and(|&f| f >= PLAYED as f64)
        })
        .filter_map(|(_, v)| v.map(|v| v as f64))
        .fold(f64::NEG_INFINITY, f64::max);
    Some((best - mine).max(0.0))
}

/// One decision of the user's, as the splits need it: the solve, the steps
/// to the decision, its view, the user's seat and their two cards.
#[derive(Clone, Copy)]
struct Decision<'a> {
    solver: &'a Solver,
    path: &'a [PathStep],
    view: &'a solver::query::NodeView,
    who: usize,
    want: (u8, u8),
    /// Pre-`play_sometimes` range frequencies (so actions originally in
    /// `[PLAYED, 2 * PLAYED)` stay solved after `play_sometimes` halves them).
    freqs: &'a [f64],
    /// Action solved on via `play_sometimes`, if any.
    aside: Option<usize>,
}

/// One split as the results keep it, or why there is none (`split_of`).
type Split = Result<serde_json::Value, &'static str>;

/// What is worked out once at one decision: the splits by `(base, target)`
/// (`why_of` and `whys_of` ask for some of the same ones), and what the
/// other player holds there (`opp_of`), which every split shares.
#[derive(Default)]
struct Splits {
    known: Vec<((usize, usize), Split)>,
    opp: Option<serde_json::Value>,
}

/// A hand's place in a 13 x 13 chart, as one number: a pair `13 * r + r`, a
/// suited hand `13 * high + low`, an offsuit hand `13 * low + high` (ranks
/// from 0 for a two to 12 for an ace). `whoCell` in web/js/hand_who.js reads it.
pub(crate) fn chart_cell(c1: u8, c2: u8) -> u16 {
    let (a, b) = (
        solver::cards::rank(c1) as u16,
        solver::cards::rank(c2) as u16,
    );
    let (hi, lo) = (a.max(b), a.min(b));
    if solver::cards::suit(c1) == solver::cards::suit(c2) {
        13 * hi + lo
    } else {
        13 * lo + hi
    }
}

/// A kind of hand as one number: `8 * made + draw` of `report::classify`
/// (`MADE` and `DRAW` there, the page's classify.js lists in the same order).
/// A holding LEVEL with the user's cards (the same hand in other suits) is
/// no better or weaker hand of its kind: it is `SAME_HAND`, as in WHY's
/// words.
pub(crate) fn kind_of(board: &[u8], c1: u8, c2: u8, level: bool) -> u16 {
    if level {
        return solver::reasons::SAME_HAND;
    }
    let (made, draw) = solver::report::classify(board, c1, c2);
    8 * made as u16 + draw as u16
}

/// A share of the other player's range in hundredths of a percent, and an
/// amount in thousandths of a big blind: whole numbers, so the many small
/// entries of `from` and `opp` stay short in the results file.
pub(crate) fn share_bp(x: f64) -> i64 {
    (x * 1e4).round() as i64
}
fn milli_bb(x: f64) -> i64 {
    (x * 1e3).round() as i64
}

/// What the other player holds at a decision, as the user's two cards meet
/// it: `{kinds: [kind, ahead, behind, ...], cells: [cell, share, ...]}`,
/// flat lists of whole numbers. A kind (`kind_of`) with the share of the
/// range that is that kind and that the user's cards are ahead of on the board
/// as it lies, and the share they are behind (the same hand, `SAME_HAND`, is
/// neither: all of it comes first); a chart cell (`chart_cell`) with the
/// share of the range it is. Shares in hundredths of a percent.
pub(crate) fn opp_of(
    solver: &Solver,
    who: usize,
    board: &[u8],
    against: &[solver::reasons::Against],
) -> serde_json::Value {
    let hands = &solver.spot.hands[1 - who];
    let mut kinds: BTreeMap<u16, [f64; 2]> = BTreeMap::new();
    let mut cells: BTreeMap<u16, f64> = BTreeMap::new();
    for a in against {
        let h = &hands[a.hand as usize];
        // the same hand is neither side's: all of it in the first place
        let side = usize::from(!a.ahead && !a.level);
        kinds
            .entry(kind_of(board, h.c1, h.c2, a.level))
            .or_default()[side] += a.share as f64;
        *cells.entry(chart_cell(h.c1, h.c2)).or_default() += a.share as f64;
    }
    let kinds: Vec<i64> = kinds
        .iter()
        .flat_map(|(&k, s)| [k as i64, share_bp(s[0]), share_bp(s[1])])
        .collect();
    let cells: Vec<i64> = cells
        .iter()
        .filter(|(_, &s)| share_bp(s) > 0)
        .flat_map(|(&c, &s)| [c as i64, share_bp(s)])
        .collect();
    serde_json::json!({ "kinds": kinds, "cells": cells })
}

/// Which of the other player's hands each part of a split comes from: one
/// entry per part (`PARTS`' order), `[]` for a part that is nothing, else
/// `[[kind, amount, share, ...], [cell, share, ...], raises]`, flat lists of
/// whole numbers. Per kind of hand (`kind_of`) what it adds to the part, in
/// thousandths of a big blind, and how much of the range is hands of that
/// kind giving the reply the part is about (a holding that calls a bet 60%
/// of the time counts 60% of itself in "called by"), in hundredths of a
/// percent; the same share per chart cell (`chart_cell`), for a small chart
/// of the hands a line of WHY means.
///
/// A RAISE can feed a part named for a call (a weaker hand's raise is value,
/// a better hand's can be a draw or a block): it counts like a call, and
/// `raises` says how much of the part's share is raises, so the page can say
/// "call or raise".
pub(crate) fn from_of(
    solver: &Solver,
    who: usize,
    board: &[u8],
    against: &[solver::reasons::Against],
) -> serde_json::Value {
    let hands = &solver.spot.hands[1 - who];
    let np = solver::reasons::PARTS.len();
    let mut kinds: Vec<BTreeMap<u16, [f64; 2]>> = vec![BTreeMap::new(); np];
    let mut cells: Vec<BTreeMap<u16, f64>> = vec![BTreeMap::new(); np];
    let mut raises = vec![0f64; np];
    for a in against {
        let h = &hands[a.hand as usize];
        let (kind, cell) = (kind_of(board, h.c1, h.c2, a.level), chart_cell(h.c1, h.c2));
        for r in &a.replies {
            let part = r.part as usize;
            let does = a.share as f64 * r.often as f64;
            if r.raise && solver::reasons::PARTS[part] != "raised" {
                raises[part] += does;
            }
            let k = kinds[part].entry(kind).or_default();
            k[0] += r.amount as f64;
            k[1] += does;
            *cells[part].entry(cell).or_default() += does;
        }
    }
    let parts: Vec<serde_json::Value> = (0..np)
        .map(|part| {
            let k: Vec<i64> = kinds[part]
                .iter()
                .filter(|(_, v)| milli_bb(v[0]) != 0 || share_bp(v[1]) > 0)
                .flat_map(|(&k, v)| [k as i64, milli_bb(v[0]), share_bp(v[1])])
                .collect();
            if k.is_empty() {
                return serde_json::json!([]);
            }
            let c: Vec<i64> = cells[part]
                .iter()
                .filter(|(_, &s)| share_bp(s) > 0)
                .flat_map(|(&c, &s)| [c as i64, share_bp(s)])
                .collect();
            serde_json::json!([k, c, share_bp(raises[part])])
        })
        .collect();
    serde_json::Value::Array(parts)
}

/// The rules a split kept with a hand was made by (`v` on it; none before 2).
/// 3: a kind of the other player's hands is ahead or behind by the board as it
/// lies, its gain or cost goes to one part whole, and a gain from a better
/// hand that stays in is named by how it comes about (`part_of` in
/// solver::reasons). 2: a river raise that the hand folds to was no bluff.
/// The page offers hands kept under older rules their WHY again (`oldRules`
/// in hand_why.js, `RULES` there is this number).
const SPLIT_RULES: u32 = 3;

/// What `target` earns the user's own cards more than `base` at their
/// decision, split as Browse's WHY splits it (`solver::reasons`), read while
/// the hand's solve is still here: `{v, base, target, river, closes, gain,
/// parts, who, how, kinds, from}` (`v`: `SPLIT_RULES`; `how`: per part its
/// amount by how the pot ends, `ReasonsHand::how`; `kinds`: what the other
/// player's kinds of hands do, `ReasonsHand::kinds`; `from`: which hands each
/// part comes from, `from_of`). One hand against the other player's whole
/// range is a small part of what the flop's solve took. `Err` says why there is nothing:
/// "plain" (the two cannot be compared, or the cards are not in the range),
/// "range" (the range hardly ever takes `base`, so the line after it is not
/// solved), "quiet" (the same for `target`).
fn split_of(
    at: &Decision,
    base: Option<usize>,
    target: Option<usize>,
    seen: &mut Splits,
) -> Result<serde_json::Value, &'static str> {
    let Decision {
        solver,
        path,
        view,
        who,
        want,
        freqs,
        aside,
    } = *at;
    let mut plan = solver
        .reasons_plan(path, base, target)
        .map_err(|_| "plain")?;
    if let Some(played) = aside {
        let solved = |a: usize, already: bool| {
            already || a == played || freqs.get(a).is_some_and(|&f| f >= PLAYED as f64)
        };
        plan.mark_solved(
            solved(plan.base, plan.base_solved),
            solved(plan.target, plan.target_solved),
        );
    }
    let key = (plan.base, plan.target);
    if let Some((_, known)) = seen.known.iter().find(|(k, _)| *k == key) {
        return known.clone();
    }
    let mut opp = None;
    let split = (|| {
        if !plan.base_solved {
            return Err("range");
        }
        if !plan.target_solved {
            return Err("quiet");
        }
        let mine = solver.spot.hands[who]
            .iter()
            .position(|h| same_combo((h.c1, h.c2), want))
            .ok_or("plain")?;
        // the other player's hands by kind, on the board as it is at the decision
        let board = solver::cards::parse_cards(&view.board.concat()).map_err(|_| "plain")?;
        let groups: Vec<u16> = solver.spot.hands[1 - who]
            .iter()
            .map(|h| {
                let (made, draw) = solver::report::classify(&board, h.c1, h.c2);
                solver::reasons::story_group(made, draw)
            })
            .collect();
        // one walk gives the hand's split and the holdings it comes from
        let (hand, against) = solver
            .reasons_one(&plan, mine, &groups)
            .map_err(|_| "plain")?;
        match (&hand.parts, hand.gain) {
            (Some(parts), Some(gain)) => {
                // to a ten-thousandth of a big blind: enough to pick words by
                let r4 = |x: &f32| (*x as f64 * 1e4).round() / 1e4;
                let how: Vec<Vec<f64>> = hand
                    .how
                    .iter()
                    .map(|h| h.iter().map(r4).collect())
                    .collect();
                let kinds: Vec<(u16, i8, [f64; 3])> = hand
                    .kinds
                    .iter()
                    .map(|(g, side, does)| (*g, *side, [0, 1, 2].map(|k| r4(&does[k]))))
                    .collect();
                opp = Some(opp_of(solver, who, &board, &against));
                Ok(serde_json::json!({
                    "v": SPLIT_RULES,
                    "base": plan.base,
                    "target": plan.target,
                    "river": plan.river,
                    "closes": plan.closes,
                    "gain": gain,
                    "parts": parts,
                    "who": hand.who,
                    "how": how,
                    "kinds": kinds,
                    "from": from_of(solver, who, &board, &against),
                }))
            }
            _ => Err("plain"),
        }
    })();
    // what the other player holds here is the same for every split
    if seen.opp.is_none() {
        seen.opp = opp;
    }
    seen.known.push((key, split.clone()));
    split
}

/// WHY for the user's own cards at their decision: what the bet (or raise)
/// gains over the check (or call). The bet explained is the user's own when
/// they made one, else the one the range makes most.
///
/// `{base, target, river, closes, gain, parts, who}`, or `{none: why}` where
/// there is nothing to say: "fold" (the user folded), "plain" (no bet or
/// raise to compare with a check or call), "range" (the range hardly ever
/// takes the check or call, so the line after it is not solved: a range bet
/// the user went along with), "quiet" (the range hardly ever makes the bet or
/// raise, and neither did the user). A hardly played action of the user's own
/// was solved on before this (`play_sometimes`), so it has its line.
fn why_of(at: &Decision, chosen: usize, seen: &mut Splits) -> serde_json::Value {
    let kind = at.view.actions[chosen].kind.as_str();
    if kind == "fold" {
        return serde_json::json!({ "none": "fold" });
    }
    let target = matches!(kind, "bet" | "raise").then_some(chosen);
    match split_of(at, None, target, seen) {
        Ok(mut split) => {
            // `whys` holds this split too, with the hands it comes from:
            // once is enough in the results file
            if let Some(split) = split.as_object_mut() {
                split.remove("from");
            }
            split
        }
        Err(why) => serde_json::json!({ "none": why }),
    }
}

/// The user's own action against EVERY other choice at the decision, one
/// split each (the louder of the two is the one explained, see
/// `reasons_plan`): why the solve's choice beats theirs when they erred, a
/// call against a fold, one bet size against another. A choice the range
/// hardly ever makes has no solved line to read and is left out; the user's
/// own was solved on before this.
fn whys_of(at: &Decision, chosen: usize, seen: &mut Splits) -> Vec<serde_json::Value> {
    (0..at.view.actions.len())
        .filter(|&other| other != chosen)
        .filter_map(|other| {
            let (base, target) = (chosen.min(other), chosen.max(other));
            split_of(at, Some(base), Some(target), seen).ok()
        })
        .collect()
}

/// How often the other player folds to each bet or raise the user has at a
/// decision, as the solve replies to someone holding the user's two cards
/// (`Solver::action_shares` leaves out the hands those cards block): what a
/// bluff there can count on. `None` for an action that is no bet or raise,
/// and for one the range hardly makes that the user did not make either,
/// since nobody was trained on the reply to it (the user's own was solved on
/// before this).
pub(crate) fn folds_of(
    solver: &Solver,
    path: &[PathStep],
    view: &solver::query::NodeView,
    freqs: &[f64],
    chosen: usize,
    want: (u8, u8),
) -> Vec<Option<f64>> {
    let mut line = path.to_vec();
    view.actions
        .iter()
        .enumerate()
        .map(|(a, action)| {
            if !matches!(action.kind.as_str(), "bet" | "raise") {
                return None;
            }
            if a != chosen && freqs[a] < PLAYED as f64 {
                return None;
            }
            line.push(PathStep::Action { index: a });
            let reply = solver.action_shares(&line, &[want.0, want.1]);
            line.pop();
            let (actions, shares) = reply.ok()?;
            let fold = actions.iter().position(|r| r.kind == "fold")?;
            Some(shares[fold])
        })
        .collect()
}

/// WHY for an answer given in practice: what a checked hand keeps with its
/// decision (`why`, `whys`, `opp`), read off the open solve. A choice the
/// range hardly makes has no solved line to read, the user's own included.
pub(crate) fn answer_whys(
    solver: &Solver,
    path: &[PathStep],
    view: &solver::query::NodeView,
    who: usize,
    want: (u8, u8),
    chosen: usize,
) -> serde_json::Value {
    let at = Decision {
        solver,
        path,
        view,
        who,
        want,
        freqs: &[],
        aside: None,
    };
    let mut seen = Splits::default();
    let why = why_of(&at, chosen, &mut seen);
    let whys = whys_of(&at, chosen, &mut seen);
    serde_json::json!({ "why": why, "whys": whys, "opp": seen.opp })
}

struct Walked {
    decisions: Vec<serde_json::Value>,
    cut: serde_json::Value,
    /// The decision at the cut, when it is to be answered.
    ask: Option<answer::Ask>,
    aside_rounds: u32,
}

/// Walk the hand through its solved flop. `Ok(None)`: STOP arrived.
fn walk_hand(
    solver: &mut Solver,
    job: &HandJob,
    solved_to: f64,
    stop: &AtomicBool,
    card: Option<&pipeline::Card>,
) -> Result<Option<Walked>, String> {
    let cards = solver::cards::parse_cards(&job.combo).map_err(|e| format!("your cards: {e}"))?;
    if cards.len() != 2 {
        return Err("your cards must be two cards".into());
    }
    let want = (cards[0], cards[1]);
    // twice what the flop took (counted now: a solve on starts its own count)
    let aside_rounds = (solver.iteration.saturating_mul(2)).clamp(ASIDE_ROUNDS.0, ASIDE_ROUNDS.1);
    let mut path: Vec<PathStep> = Vec::new();
    let mut out = Walked {
        decisions: Vec::new(),
        cut: serde_json::Value::Null,
        ask: None,
        aside_rounds: 0,
    };
    // what was played on this street so far
    let mut line: Vec<answer::Played> = Vec::new();
    for (n, step) in job.steps.iter().enumerate() {
        let (who, action, to) = match step {
            Step::Card { card } => {
                path.push(PathStep::Card { card: card.clone() });
                line.clear();
                continue;
            }
            Step::Action { who, action, to } => (*who, action.as_str(), *to),
        };
        let view = match solver.node_view(&path) {
            Ok(v) => v,
            // the tree ended before the hand did (an all-in the menu rounded to)
            Err(_) => break,
        };
        if view.player.map(|p| p as usize) != Some(who) {
            if view.player.is_none() {
                break; // both all-in in the tree: only cards are left
            }
            out.cut = serde_json::json!({
                "street": view.street, "who": "tree",
                "why": "the action does not fit the tree here",
            });
            break;
        }
        let freqs = range_freqs(&view);
        let chosen = match pick_action(&view.actions, action, to) {
            Ok(i) => i,
            Err(why) => {
                out.cut = serde_json::json!({"street": view.street, "who": "tree", "why": why});
                break;
            }
        };
        line.push(answer::Played::of(&view, who, chosen));
        if who != job.hero {
            if freqs[chosen] < PLAYED as f64 {
                // No solved range makes this play, so the user's answer to
                // it has no check. Its pot odds still want an equity beside
                // them, and one can be said honestly: the user's cards
                // against everything the other player holds here, before
                // the play (the page says that this is what it is).
                let eq = view.players[job.hero]
                    .hands
                    .iter()
                    .find(|h| same_combo((h.c1, h.c2), want))
                    .and_then(|h| h.eq);
                let bet = PathStep::Action { index: chosen };
                out.cut = serde_json::json!({
                    "street": view.street, "who": "other",
                    "action": view.actions[chosen].label, "freq": freqs[chosen],
                    "eq": eq,
                    // what the user's chips are worth there
                    "prices": solver.prices(&[&path[..], &[bet]].concat())?,
                });
                if job.answer {
                    let next = job.steps.get(n + 1);
                    out.ask = answer::Ask::of(solver, job, &path, &view, line, next);
                }
                break;
            }
            path.push(PathStep::Action { index: chosen });
            continue;
        }
        // the user's decision
        let held = view.players[who]
            .hands
            .iter()
            .find(|h| same_combo((h.c1, h.c2), want));
        let mine = held.and_then(|h| h.strategy.clone());
        // how often these cards win at showdown against what the other
        // player brings here, with no more betting
        let eq = held.and_then(|h| h.eq);
        // how much of the user's cards the solve still brings here (1 = all)
        let held = held.map_or(0.0, |h| {
            if h.weight > 0.0 {
                (h.reach / h.weight) as f64
            } else {
                0.0
            }
        });
        let mut aside = false;
        if view.actions[chosen].kind != "fold" && freqs[chosen] < PLAYED as f64 {
            // nobody was trained behind this action: make the range take it
            // and solve on, so its value is read off solved play
            solver.play_sometimes(&path, &[chosen])?;
            let target = (solved_to * 0.5).clamp(ASIDE_TARGET.0, ASIDE_TARGET.1);
            // another hand's flop may be on the card: this one takes its turn
            let mut solve_on = || report_solve(solver, aside_rounds, target, stop);
            let (its, pct, _) = match card {
                Some(card) => card.alone(solve_on),
                None => solve_on(),
            };
            if pct < 0.0 {
                return Ok(None);
            }
            solver.ensure_symmetric();
            out.aside_rounds += its;
            aside = true;
        }
        let exploit = solver.exploit_view(&path, who)?;
        let evs: Vec<Option<f32>> = exploit
            .hands
            .iter()
            .find(|h| same_combo((h.c1, h.c2), want))
            .and_then(|h| h.evs.clone())
            .unwrap_or_default();
        let loss = loss_of(&evs, &freqs, &view.actions, chosen);
        let at = Decision {
            solver,
            path: &path,
            view: &view,
            who,
            want,
            freqs: &freqs,
            aside: aside.then_some(chosen),
        };
        let mut seen = Splits::default();
        let why = why_of(&at, chosen, &mut seen);
        let whys = whys_of(&at, chosen, &mut seen);
        // what the other player holds here, for the hands behind a line of WHY
        let opp = seen.opp.take().unwrap_or(serde_json::Value::Null);
        let folds = folds_of(solver, &path, &view, &freqs, chosen, want);
        // the river alone, once per bet size, from the ranges of this solve
        let bet = (action == "bet").then_some(to);
        let sizes = match river_sizes::compare(&job.spot, &view, who, want, bet, stop) {
            Ok(Some(sizes)) => sizes,
            Ok(None) => return Ok(None),
            // the check does not hang on this
            Err(why) => serde_json::json!({ "none": "failed", "why": why }),
        };
        out.decisions.push(serde_json::json!({
            "street": view.street,
            "board": view.board,
            "pot": view.pot,
            "actions": view.actions,
            "freqs": freqs,
            "mine": mine,
            "held": held,
            "chosen": chosen,
            "evs": evs,
            "loss": loss,
            "aside": aside,
            // why the bet earns more or less than the check with these cards
            "why": why,
            // the user's action against every other choice here
            "whys": whys,
            // the other player's range here by kind of hand and chart cell
            "opp": opp,
            // the user's equity with these cards, for the pot odds
            "eq": eq,
            // per action: how often the other player folds to that bet
            "folds": folds,
            // with prizes or a side game: what chips are worth here
            "prices": solver.prices(&path)?,
            // on the river: what every size of bet would have earned
            "sizes": sizes,
            // where Browse opens: the steps before this decision
            "path": path,
        }));
        path.push(PathStep::Action { index: chosen });
    }
    Ok(Some(out))
}

enum JobErr {
    Stopped,
    Failed(String),
    /// `gpu_only`: this flop is too big for the card, the run goes on.
    Left(String),
    /// `gpu_only`: the card cannot be used, the run ends.
    NoCard(String),
}

/// Under this much free memory (MB) no flop runs on the card: it is full,
/// or its driver has stopped and reports nothing free.
const CARD_FLOOR_MB: u64 = 2_000;
/// A flop whose estimate is under this share of the card's FREE memory has
/// plenty of room: when it still fails, the card is at fault, not the flop.
const ROOMY: f64 = 0.6;

/// Memory a flop needs, in tenths of a GB. It is rounded up and `gb_free`
/// down, so a flop that just does not fit never reads "needs 9 GB, 9 GB free".
fn gb_needed(mb: f64) -> String {
    format!("{:.1} GB", (mb / 100.0).ceil() / 10.0)
}

/// Memory that is free, the other half of `gb_needed`.
fn gb_free(mb: f64) -> String {
    format!("{:.1} GB", (mb / 100.0).floor() / 10.0)
}

/// `gpu_only`, and the card did not solve a flop of about `need_mb`: is it
/// the flop (too big for what is free on the card now: leave it out, the run
/// goes on) or the card (full, or its driver has stopped: end the run and
/// say so)? A run that went on with a card that cannot be used would leave
/// out every flop.
fn card_verdict(need_mb: f64, card: Option<(u64, u64)>, why: &str) -> JobErr {
    let Some((free, total)) = card else {
        return JobErr::NoCard(match card_trouble() {
            Some(why) => format!("The graphics card cannot be used: {why}."),
            None => "No graphics card is answering.".into(),
        });
    };
    let room = format!(
        "{} of its {:.0} GB are free",
        gb_free(free as f64),
        total as f64 / 1000.0
    );
    if free < CARD_FLOOR_MB {
        return JobErr::NoCard(format!(
            "The graphics card has no room for a flop ({room})."
        ));
    }
    if need_mb < ROOMY * free as f64 {
        return JobErr::NoCard(format!(
            "The graphics card could not take a flop of about {} ({room}; {why}).",
            gb_needed(need_mb)
        ));
    }
    JobErr::Left(format!(
        "This flop needs about {} on the graphics card, and {room}.",
        gb_needed(need_mb)
    ))
}

/// How much each flop's solve needs (the graphics card estimate, MB; a flop
/// of three counts what two players of the same solving time would need), on
/// a few threads; 0 for a flop that cannot be built, which then fails first.
/// `seen` hears how many are done. `None` when stopped.
fn size_up(
    jobs: &[Job],
    stop: &AtomicBool,
    cap_mb: f64,
    seen: &(dyn Fn(usize) + Sync),
) -> Option<Vec<f64>> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done = std::sync::atomic::AtomicUsize::new(0);
    let sizes: Vec<Mutex<f64>> = jobs.iter().map(|_| Mutex::new(0.0)).collect();
    let threads = std::thread::available_parallelism()
        .map_or(2, |n| n.get())
        .clamp(1, 8);
    let card_mb = batch_card_mb();
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= jobs.len() || stop.load(Ordering::Relaxed) {
                    return;
                }
                *lock_unpoisoned(&sizes[i]) = jobs[i].size(cap_mb, card_mb);
                seen(done.fetch_add(1, Ordering::Relaxed) + 1);
            });
        }
    });
    if stop.load(Ordering::Relaxed) {
        return None;
    }
    Some(
        sizes
            .into_iter()
            .map(|m| m.into_inner().unwrap_or(0.0))
            .collect(),
    )
}

/// The order to solve in: every job once, the smallest first when sized. The
/// flops of three players (`three`) come after all of two, which are the
/// quicker ones and the surer.
fn solve_order(three: &[bool], sizes: Option<&[f64]>) -> Vec<usize> {
    let mut order: Vec<usize> = (0..three.len()).collect();
    if let Some(sizes) = sizes {
        // a stable sort: flops of one size stay in the file's order
        order.sort_by(|&a, &b| sizes[a].total_cmp(&sizes[b]));
    }
    order.sort_by_key(|&i| three[i]);
    order
}

/// What the hands of a check have in common.
struct Check<'a> {
    stop: &'a AtomicBool,
    max_iterations: u32,
    target: f64,
    cap_mb: f64,
    gpu_only: bool,
    share: &'a share::ShareState,
    /// Hears each accuracy check of a hand's flop: the rounds so far and how
    /// close it is (% of the pot).
    seen: &'a (dyn Fn(u32, f64) + Sync),
    /// The other hands of an overlapped check (see pipeline.rs): their
    /// memory and the card they share. `None`: one hand at a time.
    batch: Option<(&'a pipeline::Room, &'a pipeline::Card)>,
}

/// A hand's flop, ready to be solved or (`solved`) to be walked.
struct Flop<'a> {
    // before `_room`: the memory is free before the claim on it is
    solver: Solver,
    /// The graphics card estimate of the solve, MB.
    need_mb: f64,
    card: CardStart,
    seconds: f64,
    solved: Option<(u32, f64, &'static str)>,
    _room: Option<pipeline::Claim<'a>>,
}

/// First step of a hand: its flop's tree and arenas.
fn set_up_job<'a>(check: &Check<'a>, job: &HandJob) -> Result<Flop<'a>, JobErr> {
    if check.stop.load(Ordering::Relaxed) {
        return Err(JobErr::Stopped);
    }
    let cfg = job.spot.to_spot_config().map_err(JobErr::Failed)?;
    set_up(check, cfg, check.batch.map(|(room, _)| room))
}

/// A spot's tree and arenas. `room`: where its memory is claimed, among the
/// other hands of the check.
fn set_up<'a>(
    check: &Check<'a>,
    cfg: SpotConfig,
    room: Option<&'a pipeline::Room>,
) -> Result<Flop<'a>, JobErr> {
    let cap_mb = check.cap_mb;
    let policy = storage_policy();
    let node_cap = node_budget(cap_mb, &cfg, policy.budget_storage());
    let built = Spot::new_with_limit(cfg, Some(node_cap)).map_err(JobErr::Failed)?;
    let card_mb = check
        .batch
        .map_or_else(batch_card_mb, |(_, card)| card.budget_mb());
    let (storage, arena_mb) = policy
        .choose(&built, cap_mb, 1.0, beside_others(card_mb))
        .map_err(|(_, arena_mb)| {
            JobErr::Failed(format!(
                "the tree is too large ({arena_mb:.0} MB of solver data, cap {cap_mb:.0} MB)"
            ))
        })?;
    let need_mb = built.vram_estimate_bytes() as f64 / 1e6;
    let room = room.map(|room| room.claim(arena_mb + batch_tree_mb(&built), cap_mb));
    let solver = Solver::with_storage(Arc::new(built), storage);
    let card = CardStart::of(&solver, card_mb.is_some());
    Ok(Flop {
        solver,
        need_mb,
        card,
        seconds: 0.0,
        solved: None,
        _room: room,
    })
}

/// Second step: the solve.
fn solve_job<'a>(check: &Check<'a>, mut flop: Flop<'a>) -> Result<Flop<'a>, JobErr> {
    let (stop, solver) = (check.stop, &mut flop.solver);
    let card = std::mem::take(&mut flop.card);
    let (max_iterations, target) = (check.max_iterations, check.target);
    let t0 = std::time::Instant::now();
    let (iterations, pct, engine) = if check.gpu_only {
        match gpu_solve(solver, max_iterations, target, stop, check.seen, card) {
            GpuRun::Done(iterations, pct) => (iterations, pct, "gpu"),
            GpuRun::Stopped(_) => return Err(JobErr::Stopped),
            GpuRun::Failed(why) => return Err(card_verdict(flop.need_mb, card_mb(), &why)),
        }
    } else {
        let seen = check.seen;
        report_solve_inner(solver, max_iterations, target, stop, seen, true, card)
    };
    if pct < 0.0 {
        return Err(JobErr::Stopped);
    }
    flop.solved = Some((iterations, pct, engine));
    flop.seconds = t0.elapsed().as_secs_f64();
    Ok(flop)
}

/// Last step: the hand walked through its solved flop.
fn read_job(check: &Check, job: &HandJob, flop: Flop) -> Result<serde_json::Value, JobErr> {
    let Flop {
        mut solver,
        seconds,
        solved,
        _room,
        ..
    } = flop;
    let (iterations, pct, engine) = solved.expect("solved before it is read");
    let t0 = std::time::Instant::now();
    solver.ensure_symmetric();
    // SHARE SOLVES may give this flop's solve, as it is, to the pool: before
    // the walk, which may solve an unsolved line of the hand on
    if let Some(lab) = &job.lab {
        share::offer_solved(
            check.share,
            share::Finished {
                solver: &solver,
                view: None,
                iterations,
                exploit_pct: pct,
                seconds: seconds + t0.elapsed().as_secs_f64(),
                source: "my-hands",
                lab: Some(lab),
            },
        );
    }
    let card = check.batch.map(|(_, card)| card);
    let Some(mut walked) =
        walk_hand(&mut solver, job, pct, check.stop, card).map_err(JobErr::Failed)?
    else {
        return Err(JobErr::Stopped);
    };
    if let Some(ask) = walked.ask {
        // in the memory the flop had (and `_room` still holds)
        drop(solver);
        walked.cut["answer"] = answer::answer(check, &ask)?;
    }
    Ok(serde_json::json!({
        "ok": true,
        "iterations": iterations,
        "exploit_pct": pct,
        "engine": engine,
        "seconds": seconds + t0.elapsed().as_secs_f64(),
        "aside_rounds": walked.aside_rounds,
        "decisions": walked.decisions,
        "cut": walked.cut,
    }))
}

/// A flop on its way through the three steps, with two players or three.
enum AnyFlop<'a> {
    Two(Box<Flop<'a>>),
    Three(Box<three::Flop3<'a>>),
}

fn set_up_any<'a>(check: &Check<'a>, job: &Job) -> Result<AnyFlop<'a>, JobErr> {
    Ok(match job {
        Job::Two(job) => AnyFlop::Two(Box::new(set_up_job(check, job)?)),
        Job::Three(job) => AnyFlop::Three(Box::new(three::set_up(check, job)?)),
    })
}

fn solve_any<'a>(check: &Check<'a>, flop: AnyFlop<'a>) -> Result<AnyFlop<'a>, JobErr> {
    Ok(match flop {
        AnyFlop::Two(flop) => AnyFlop::Two(Box::new(solve_job(check, *flop)?)),
        AnyFlop::Three(flop) => AnyFlop::Three(Box::new(three::solve(check, *flop)?)),
    })
}

fn read_any(check: &Check, job: &Job, flop: AnyFlop) -> Result<serde_json::Value, JobErr> {
    match (job, flop) {
        (Job::Two(job), AnyFlop::Two(flop)) => read_job(check, job, *flop),
        (Job::Three(job), AnyFlop::Three(flop)) => three::read(check, job, *flop),
        _ => unreachable!("a flop is read with the job it was set up from"),
    }
}

/// One hand on its own, step after step.
#[cfg(test)]
fn run_job(
    stop: &AtomicBool,
    job: &HandJob,
    max_iterations: u32,
    target: f64,
    cap_mb: f64,
    gpu_only: bool,
    share: &share::ShareState,
) -> Result<serde_json::Value, JobErr> {
    let check = Check {
        stop,
        max_iterations,
        target,
        cap_mb,
        gpu_only,
        share,
        seen: &|_, _| {},
        batch: None,
    };
    read_job(&check, job, solve_job(&check, set_up_job(&check, job)?)?)
}

// ------------------------------------------------------------ endpoints --

fn check_job(job: &HandJob) -> Result<(), String> {
    let at = |e: String| format!("hand {}: {e}", job.id);
    if job.hero > 1 {
        return Err(at("hero must be 0 or 1".into()));
    }
    job.spot.to_spot_config().map_err(at)?;
    for (who, text) in [("first", &job.spot.range_oop), ("last", &job.spot.range_ip)] {
        let r = Range::parse(text).map_err(|e| at(format!("{who} range: {e}")))?;
        if r.weights.iter().all(|w| *w <= 0.0) {
            return Err(at(format!("the {who} player's range is empty")));
        }
    }
    let (pot, stack) = (job.spot.starting_pot, job.spot.effective_stack);
    if !(pot.is_finite() && pot > 0.0 && stack.is_finite() && stack > 0.0) {
        return Err(at("pot and stacks must be positive".into()));
    }
    check_cards(&job.spot.board, &job.combo, &job.steps, 2).map_err(at)
}

/// The flop, the user's cards and the steps of a hand with `players` on it.
fn check_cards(board: &str, combo: &str, steps: &[Step], players: usize) -> Result<(), String> {
    let board = solver::cards::parse_cards(board)?;
    if board.len() != 3 {
        return Err("the spot starts on the flop: three board cards".into());
    }
    let combo = solver::cards::parse_cards(combo).map_err(|e| format!("your cards: {e}"))?;
    if combo.len() != 2 {
        return Err("your cards must be two cards".into());
    }
    let mut seen = 0u64;
    for &c in &board {
        seen |= solver::cards::card_mask(c);
    }
    for &c in &combo {
        if seen & solver::cards::card_mask(c) != 0 {
            return Err("your cards overlap the board".into());
        }
        seen |= solver::cards::card_mask(c);
    }
    for step in steps {
        match step {
            Step::Action { who, .. } => {
                if *who >= players {
                    return Err(format!("a step's player must be 0 to {}", players - 1));
                }
            }
            Step::Card { card } => {
                let c = solver::cards::card_from_str(card)?;
                if seen & solver::cards::card_mask(c) != 0 {
                    return Err("a dealt card overlaps the board or your cards".into());
                }
                seen |= solver::cards::card_mask(c);
            }
        }
    }
    Ok(())
}

pub(crate) async fn run(
    State(state): State<Arc<AppState>>,
    Json(req): Json<RunRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let doc = doc_path(&req.name).map_err(bad_request)?;
    if req.jobs.is_empty() || req.jobs.len() > MAX_JOBS {
        return Err(bad_request(format!("send 1 to {MAX_JOBS} hands")));
    }
    if !(req.target.is_finite() && req.target > 0.0) || req.max_iterations == 0 {
        return Err(bad_request("target and max_iterations must be positive"));
    }
    for job in &req.jobs {
        job.check().map_err(bad_request)?;
    }
    if req.gpu_only && card_mb().is_none() {
        return Err((
            StatusCode::CONFLICT,
            match card_trouble() {
                Some(why) => format!("GPU only is ticked, but the graphics card cannot be used: {why}"),
                None => "GPU only is ticked, but no graphics card is answering. If this PC has one, close GTOpen and start it again; if not, untick GPU only.".into(),
            },
        ));
    }
    std::fs::create_dir_all(hands_dir()).map_err(|e| bad_request(e.to_string()))?;
    let lock;
    {
        // one lock scope for both checks: a report and a hands run never
        // start side by side (`claim_report` looks at this status too)
        let report = lock_unpoisoned(&state.report);
        if report.running {
            return Err((
                StatusCode::CONFLICT,
                "A report is running. The hands can be checked when it ends.".into(),
            ));
        }
        let mut st = lock_unpoisoned(&state.hands.status);
        let taken = || {
            (
                StatusCode::CONFLICT,
                "Hands are being checked already.".to_string(),
            )
        };
        if st.running {
            return Err(taken());
        }
        // another program on the same folder and card: the lock decides, in
        // one step, so two programs asked at the same moment cannot both
        // start. A folder that cannot be locked at all (some network
        // drives) is left with the mark alone, as before the lock.
        let held = match claim_in(&hands_dir()) {
            Ok(Some(lock)) => Some(lock),
            Ok(None) => return Err(taken()),
            Err(e) => {
                eprintln!("hands: saves/hands cannot be locked ({e}); going by the mark alone");
                None
            }
        };
        // the mark is still asked: a program built before the lock keeps
        // only the mark, and a program that was killed leaves a fresh one
        // for a few seconds (`MARK_STALE_MS`)
        if elsewhere_in(&hands_dir()).is_some() {
            return Err(taken());
        }
        lock = held;
        state.hands.stop.store(false, Ordering::Relaxed);
        *st = HandsStatus {
            running: true,
            name: req.name.clone(),
            total: req.jobs.len(),
            ..Default::default()
        };
        // a STOP left over from an earlier check is not for this one
        let _ = std::fs::remove_file(hands_dir().join(STOP_FILE));
        let _ = write_atomic(
            &hands_dir().join(MARK_FILE),
            &mark_of(std::process::id(), now_ms(), &st),
        );
    }
    let app = state.clone();
    std::thread::spawn(move || {
        let t0 = std::time::Instant::now();
        let marking = Arc::new(AtomicBool::new(true));
        let mark = keep_mark(app.clone(), marking.clone());
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            share::make_way(&app);
            let out = flops_path(&doc);
            let mut results = read_results(&doc);
            let cap_mb = mem_cap_beside_mb();
            let save = |results: &BTreeMap<String, serde_json::Value>| {
                write_atomic(&out, &serde_json::json!({ "results": results }))
            };
            // quickest first: every flop is sized up, then the smallest go first
            let sizes = if req.order == Order::Quickest {
                lock_unpoisoned(&app.hands.status).phase = "sizing".into();
                let sizes = size_up(&req.jobs, &app.hands.stop, cap_mb, &|k| {
                    let mut st = lock_unpoisoned(&app.hands.status);
                    st.done = k;
                    st.seconds = t0.elapsed().as_secs_f64();
                });
                let mut st = lock_unpoisoned(&app.hands.status);
                st.phase.clear();
                st.done = 0;
                match sizes {
                    Some(sizes) => Some(sizes),
                    None => return Ok((0, None)),
                }
            } else {
                None
            };
            let all: f64 = sizes.as_ref().map_or(0.0, |s| s.iter().sum());
            let (mut done, mut left, mut worked, mut fatal) = (0, 0, 0.0, None);
            let t1 = std::time::Instant::now();
            // While the card solves one flop, the next is set up and the last
            // is read (pipeline.rs). Without a card the solve itself uses
            // every core, so the hands go one after the other.
            let (room, card) = (pipeline::Room::default(), pipeline::Card::new());
            let overlap = card.budget_mb().is_some();
            #[cfg(feature = "card")]
            let _keep = overlap.then(solver::gpu::KeepStaging::new);
            let check = Check {
                stop: &app.hands.stop,
                max_iterations: req.max_iterations,
                target: req.target,
                cap_mb,
                gpu_only: req.gpu_only,
                share: &app.share,
                seen: &|round, pct| {
                    if let Some(clock) = &mut *lock_unpoisoned(&app.hands.clock) {
                        clock.saw(round, pct);
                    }
                },
                batch: overlap.then_some((&room, &card)),
            };
            let three: Vec<bool> = req
                .jobs
                .iter()
                .map(|job| matches!(job, Job::Three(_)))
                .collect();
            let order = solve_order(&three, sizes.as_deref());
            let job = |i: usize| &req.jobs[order[i]];
            pipeline::run(
                order.len(),
                overlap,
                |i| set_up_any(&check, job(i)),
                |i, flop| {
                    lock_unpoisoned(&app.hands.status).hand = job(i).id().clone();
                    let clock = FlopClock::of(&check, three[order[i]], &app.hands.stop);
                    *lock_unpoisoned(&app.hands.clock) = Some(clock);
                    let solved = card.alone(|| solve_any(&check, flop));
                    *lock_unpoisoned(&app.hands.clock) = None;
                    solved
                },
                |i, flop| read_any(&check, job(i), flop),
                |i, checked| {
                    let result = match checked {
                        Ok(r) => r,
                        Err(JobErr::Stopped) => return false,
                        // one hand that cannot be solved does not end the run
                        Err(JobErr::Failed(e)) => serde_json::json!({"ok": false, "error": e}),
                        // kept, so the page can say why; CHECK THE REST tries it again
                        Err(JobErr::Left(e)) => {
                            serde_json::json!({"ok": false, "left": "gpu", "error": e})
                        }
                        Err(JobErr::NoCard(e)) => {
                            // a hand solved again says so itself; one that was
                            // never solved stays unsolved, for CHECK THE REST
                            let id = job(i).id();
                            let checked = results.get(id).is_some_and(|r| r["ok"] == true);
                            if checked {
                                let failed = serde_json::json!({"ok": false, "error": e});
                                keep_result(&mut results, id, failed);
                            }
                            fatal = Some((e, checked));
                            // the hand after this one may be on the card
                            app.hands.stop.store(true, Ordering::Relaxed);
                            return false;
                        }
                    };
                    // a hand whose flop was solved: with the option to also solve
                    // on the pool's bet sizes, its Lab situation goes on the
                    // worker's list, on a new random flop
                    if let (Job::Two(two), true) = (job(i), result["ok"] == true) {
                        if let Some(lab) = &two.lab {
                            share::offer_hand(&app.share, lab);
                        }
                    }
                    let too_big = result["left"] == "gpu";
                    if !keep_result(&mut results, job(i).id(), result) && too_big {
                        left += 1;
                    }
                    done = i + 1;
                    worked += sizes.as_ref().map_or(0.0, |s| s[order[i]]);
                    {
                        let mut st = lock_unpoisoned(&app.hands.status);
                        st.done = done;
                        st.left = left;
                        // the clock of the solving alone: the page works the pace out of it
                        st.seconds = t1.elapsed().as_secs_f64();
                        st.work = if all > 0.0 { worked / all } else { 0.0 };
                    }
                    // (a flop of three takes minutes: none is lost)
                    if done % 4 == 0 || three[order[i]] {
                        let _ = save(&results);
                    }
                    true
                },
            );
            lock_unpoisoned(&app.hands.status).left = left;
            save(&results).map(|_| (done, fatal))
        }));
        marking.store(false, Ordering::Relaxed);
        let _ = mark.join();
        // (still there after a crash)
        *lock_unpoisoned(&app.hands.clock) = None;
        let mut st = lock_unpoisoned(&app.hands.status);
        st.running = false;
        st.seconds = t0.elapsed().as_secs_f64();
        match outcome {
            Ok(Ok((done, fatal))) => {
                st.done = done;
                if let Some((why, checked)) = fatal {
                    let (kept, again) = if checked {
                        (" The hand keeps its earlier check.", "try again")
                    } else {
                        ("", "press CHECK THE REST")
                    };
                    st.error = format!(
                        "{why} The check stopped there and solved nothing on the processor.{kept} Close other programs that use the card, or close GTOpen and start it again, then {again}."
                    );
                }
            }
            Ok(Err(e)) => st.error = format!("could not save the results: {e}"),
            Err(p) => {
                eprintln!("hands worker panicked: {}", panic_msg(p.as_ref()));
                st.error = format!("the check crashed: {}", panic_msg(p.as_ref()));
            }
        }
        drop(st);
        // the mark is gone and this program says so: the next check may start
        drop(lock);
        // a report that asked for the slot meanwhile starts now
        report_queue::start_next(&app);
    });
    let app = state.clone();
    let _ = tokio::task::spawn_blocking(move || share::make_way(&app)).await;
    Ok(Json(serde_json::json!({"ok": true})))
}

/// This program's check, running or the last one; while none runs here, the
/// check another program on this folder is running.
pub(crate) async fn status(State(state): State<Arc<AppState>>) -> Json<HandsStatus> {
    let own = state.hands.told();
    if own.running {
        return Json(own);
    }
    Json(elsewhere_in(&hands_dir()).unwrap_or(own))
}

pub(crate) async fn stop(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    state.hands.stop.store(true, Ordering::Relaxed);
    // the check runs in another program: it reads this file within seconds
    if !state.hands.running() && elsewhere_in(&hands_dir()).is_some() {
        let _ = std::fs::write(hands_dir().join(STOP_FILE), "stop");
    }
    Json(serde_json::json!({"ok": true}))
}

/// The sessions, newest first: the name and the `summary` its document holds.
/// `card`: this GTOpen can use a graphics card, so that "GPU only" means something.
pub(crate) async fn list() -> Json<serde_json::Value> {
    let mut rows: Vec<(std::time::SystemTime, serde_json::Value)> = Vec::new();
    if let Ok(dir) = std::fs::read_dir(hands_dir()) {
        for entry in dir.flatten() {
            let path = entry.path();
            let Some(file) = path.file_name().and_then(|f| f.to_str()) else {
                continue;
            };
            if !file.ends_with(".json")
                || file.ends_with(".flops.json")
                || file.ends_with(".notes.json")
            {
                continue;
            }
            let Some(doc) = read_json(&path) else {
                continue;
            };
            let modified = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            rows.push((
                modified,
                serde_json::json!({
                    "name": file.trim_end_matches(".json"),
                    "summary": doc["summary"],
                }),
            ));
        }
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.0));
    Json(serde_json::json!({
        "sessions": rows.into_iter().map(|r| r.1).collect::<Vec<_>>(),
        "card": cfg!(feature = "card"),
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NameRequest {
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GetRequest {
    name: String,
    /// Leave the document out: the page has it and only wants the flop
    /// results that came in since (a check that is running).
    #[serde(default)]
    results_only: bool,
}

pub(crate) async fn get(Json(req): Json<GetRequest>) -> Result<Json<serde_json::Value>, ApiError> {
    let path = doc_path(&req.name).map_err(bad_request)?;
    if req.results_only {
        return Ok(Json(serde_json::json!({
            "name": req.name,
            "results": read_results(&path),
            "notes": read_notes(&path).unwrap_or_default(),
        })));
    }
    let doc = read_json(&path).ok_or((
        StatusCode::NOT_FOUND,
        "no such session of hands".to_string(),
    ))?;
    Ok(Json(serde_json::json!({
        "name": req.name,
        "doc": doc,
        "results": read_results(&path),
        "notes": read_notes(&path).unwrap_or_default(),
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SaveRequest {
    name: String,
    doc: serde_json::Value,
    /// Drop the flop results kept under this name (a new file under an old name).
    #[serde(default)]
    fresh: bool,
}

pub(crate) async fn save(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SaveRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = doc_path(&req.name).map_err(bad_request)?;
    if !req.doc.is_object() {
        return Err(bad_request("the session document must be an object"));
    }
    std::fs::create_dir_all(hands_dir()).map_err(|e| bad_request(e.to_string()))?;
    if req.fresh && busy(&state).is_some_and(|st| doc_path(&st.name).ok().as_ref() == Some(&path)) {
        return Err((
            StatusCode::CONFLICT,
            "These hands are being checked. Stop the check first.".into(),
        ));
    }
    write_atomic(&path, &req.doc).map_err(bad_request)?;
    // only now: on a full disk the session stays as it was, with its results
    if req.fresh {
        let _ = std::fs::remove_file(flops_path(&path));
    }
    Ok(Json(serde_json::json!({"ok": true})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct NoteRequest {
    name: String,
    id: String,
    /// Left out: the tag stays as it is ("" takes it off). `note` likewise.
    #[serde(default)]
    tag: Option<String>,
    #[serde(default)]
    note: Option<String>,
}

/// The user's own tag and note on one hand.
pub(crate) async fn note(
    Json(req): Json<NoteRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = doc_path(&req.name).map_err(bad_request)?;
    // a session deleted in another window does not leave a file of notes
    if !path.exists() {
        return Err((
            StatusCode::NOT_FOUND,
            "no such session of hands".to_string(),
        ));
    }
    if req.id.is_empty() || req.tag.as_ref().is_some_and(|t| t.chars().count() > 20) {
        return Err(bad_request("not a hand, or not a tag"));
    }
    let now = change_note(&path, &req.id, req.tag, req.note).map_err(bad_request)?;
    Ok(Json(serde_json::json!({"ok": true, "note": now})))
}

pub(crate) async fn delete(
    State(state): State<Arc<AppState>>,
    Json(req): Json<NameRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let path = doc_path(&req.name).map_err(bad_request)?;
    {
        if busy(&state).is_some_and(|st| doc_path(&st.name).ok().as_ref() == Some(&path)) {
            return Err((
                StatusCode::CONFLICT,
                "These hands are being checked. Stop the check first.".into(),
            ));
        }
    }
    let _ = std::fs::remove_file(flops_path(&path));
    let _one = lock_unpoisoned(&NOTES);
    crate::delete_file(&path)?;
    let _ = std::fs::remove_file(notes_path(&path));
    Ok(Json(serde_json::json!({"ok": true})))
}

#[cfg(test)]
#[path = "why_check_tests.rs"]
mod why_check_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn act(kind: &str, amount: f64) -> solver::query::ActionView {
        solver::query::ActionView {
            label: kind.to_string(),
            kind: kind.to_string(),
            amount,
        }
    }

    #[test]
    fn a_real_bet_takes_the_nearest_size_and_misfits_say_why() {
        let facing = [
            act("fold", 0.0),
            act("call", 4.0),
            act("raise", 12.0),
            act("raise", 40.0),
        ];
        assert_eq!(pick_action(&facing, "call", 0.0), Ok(1));
        assert_eq!(pick_action(&facing, "raise", 14.0), Ok(2));
        assert_eq!(pick_action(&facing, "raise", 33.0), Ok(3));
        // a "bet" in the file where the tree calls it a raise still fits
        assert_eq!(pick_action(&facing, "bet", 10.0), Ok(2));
        assert!(pick_action(&facing, "check", 0.0).is_err());
        let open = [act("check", 0.0), act("bet", 2.0)];
        assert!(pick_action(&open, "fold", 0.0).is_err());
        let closed = [act("fold", 0.0), act("call", 9.0)];
        assert!(pick_action(&closed, "raise", 30.0).is_err());
    }

    #[tokio::test]
    async fn a_session_that_cannot_be_written_keeps_its_results() {
        let path = doc_path("unit-no-room").unwrap();
        let flops = flops_path(&path);
        let fresh = || {
            save(
                State(Arc::new(AppState::default())),
                Json(SaveRequest {
                    name: "unit-no-room".into(),
                    doc: serde_json::json!({"v": 1}),
                    fresh: true,
                }),
            )
        };
        // a folder in the document's place: it cannot be written, as on a full disk
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(&flops, "{}").unwrap();
        assert!(fresh().await.is_err());
        assert!(flops.exists(), "the last check's results are still there");
        std::fs::remove_dir(&path).unwrap();
        assert!(fresh().await.is_ok());
        assert!(!flops.exists(), "a new check does not keep the old results");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn the_loss_is_measured_against_solved_actions_only() {
        let evs = [Some(1.0), Some(3.0), Some(9.0)];
        // the third action is hardly played: its value is not solved play
        let freqs = [0.5, 0.48, 0.02];
        let actions = [act("check", 0.0), act("bet", 3.0), act("bet", 6.0)];
        assert_eq!(loss_of(&evs, &freqs, &actions, 0), Some(2.0));
        assert_eq!(loss_of(&evs, &freqs, &actions, 1), Some(0.0));
        // played, it counts for itself and gave nothing up
        assert_eq!(loss_of(&evs, &freqs, &actions, 2), Some(0.0));
        assert_eq!(
            loss_of(&[None, Some(1.0)], &[0.5, 0.5], &actions[..2], 0),
            None
        );
        // a fold has no line after it: it always counts even when freqs[fold] < PLAYED
        let facing = [act("fold", 0.0), act("call", 4.0), act("raise", 12.0)];
        let f_evs = [Some(0.0), Some(-2.5), Some(-3.0)];
        let f_freqs = [0.02, 0.80, 0.18];
        assert_eq!(loss_of(&f_evs, &f_freqs, &facing, 1), Some(2.5));
        assert_eq!(loss_of(&f_evs, &f_freqs, &facing, 0), Some(0.0));
    }

    #[test]
    fn a_check_in_another_program_is_read_from_its_mark() {
        let running = HandsStatus {
            running: true,
            name: "NL10 May".into(),
            done: 12,
            total: 40,
            hand: "77".into(),
            seconds: 150.0,
            ..Default::default()
        };
        let mark = mark_of(100, 50_000, &running);
        let seen = read_mark(&mark, 200, 51_000).expect("another program's fresh mark");
        assert!(seen.running);
        assert_eq!(
            (seen.name.as_str(), seen.done, seen.total),
            ("NL10 May", 12, 40)
        );
        assert_eq!(seen.hand, "77");
        // this program's own mark, a mark nobody keeps fresh, an ended check
        assert!(read_mark(&mark, 100, 51_000).is_none());
        assert!(read_mark(&mark, 200, 50_000 + MARK_STALE_MS + 1).is_none());
        let ended = HandsStatus {
            running: false,
            ..running.clone()
        };
        assert!(read_mark(&mark_of(100, 50_000, &ended), 200, 51_000).is_none());
        assert!(read_mark(&serde_json::json!({"pid": 100}), 200, 51_000).is_none());
        // a clock set back does not hide a check
        assert!(read_mark(&mark, 200, 40_000).is_some());
    }

    #[test]
    fn a_mark_file_is_found_in_the_sessions_folder() {
        let dir = std::env::temp_dir().join(format!("gtopen-hands-mark-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(elsewhere_in(&dir).is_none());
        let running = HandsStatus {
            running: true,
            name: "a".into(),
            total: 3,
            ..Default::default()
        };
        // another program's process id: never this test's own
        let other = std::process::id().wrapping_add(1);
        write_atomic(&dir.join(MARK_FILE), &mark_of(other, now_ms(), &running)).unwrap();
        assert_eq!(elsewhere_in(&dir).map(|s| s.total), Some(3));
        write_atomic(
            &dir.join(MARK_FILE),
            &mark_of(std::process::id(), now_ms(), &running),
        )
        .unwrap();
        assert!(elsewhere_in(&dir).is_none());
        std::fs::write(dir.join(MARK_FILE), "{ half a fi").unwrap();
        assert!(elsewhere_in(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_windows_that_save_a_session_at_once_leave_it_whole() {
        let dir = std::env::temp_dir().join(format!("gtopen-hands-twice-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("evening.json");
        // one window has a hand more than the other
        let docs = [300, 299].map(|n| serde_json::json!({ "hands": vec!["x".repeat(400); n] }));
        for _ in 0..500 {
            let saved = std::thread::scope(|s| {
                let both = docs.each_ref().map(|d| s.spawn(|| write_atomic(&path, d)));
                both.map(|save| save.join().unwrap())
            });
            assert_eq!(saved, [Ok(()), Ok(())]);
            let kept = read_json(&path).expect("the session can be read");
            assert!(docs.contains(&kept));
        }
        let left = std::fs::read_dir(&dir).unwrap().count();
        assert_eq!(left, 1, "nothing is left beside the session");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_tag_and_a_note_change_apart_and_stay_beside_the_session() {
        let dir = std::env::temp_dir().join(format!("gtopen-hands-notes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let doc = dir.join("NL10 May.json");
        let set = |id: &str, tag: Option<&str>, note: Option<&str>| {
            change_note(&doc, id, tag.map(String::from), note.map(String::from)).unwrap()
        };
        assert!(read_notes(&doc).unwrap().is_empty());
        assert_eq!(set("a", Some("blue"), None).tag, "blue");
        let both = set("a", None, Some("he had it\nagain"));
        assert_eq!(
            (both.tag.as_str(), both.note.as_str()),
            ("blue", "he had it\nagain")
        );
        set("b", None, Some(&"x".repeat(NOTE_MAX + 5)));
        let all = read_notes(&doc).unwrap();
        assert_eq!(all["a"], both);
        assert_eq!(all["b"].note.len(), NOTE_MAX);
        // nothing left of a hand: it is not in the file
        set("b", None, Some("  \n"));
        set("a", Some(""), None);
        assert_eq!(set("a", None, Some("")), HandNote::default());
        assert!(read_notes(&doc).unwrap().is_empty());
        // changes made at the same moment all stay
        std::thread::scope(|s| {
            for i in 0..16 {
                let set = &set;
                s.spawn(move || set(&format!("h{i}"), Some("teal"), None));
            }
        });
        assert_eq!(read_notes(&doc).unwrap().len(), 16);
        // a file that cannot be read is left alone
        std::fs::write(notes_path(&doc), "{ half").unwrap();
        assert!(change_note(&doc, "a", Some("blue".into()), None).is_err());
        assert_eq!(std::fs::read_to_string(notes_path(&doc)).unwrap(), "{ half");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn lock_dir(tag: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("gtopen-hands-lock-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Many checks asked for at the same moment: exactly one starts, and
    /// the next may start once it has ended.
    #[test]
    fn only_one_check_gets_the_folder_at_a_time() {
        let dir = lock_dir("many");
        for _ in 0..20 {
            let gate = Arc::new(std::sync::Barrier::new(16));
            let asked: Vec<_> = (0..16)
                .map(|_| {
                    let (dir, gate) = (dir.clone(), gate.clone());
                    std::thread::spawn(move || {
                        gate.wait();
                        claim_in(&dir).unwrap()
                    })
                })
                .collect();
            // every answer is kept until all are in: a winner that let go
            // early would make room for a second one
            let got: Vec<_> = asked.into_iter().map(|t| t.join().unwrap()).collect();
            assert_eq!(got.iter().filter(|l| l.is_some()).count(), 1);
        }
        let first = claim_in(&dir)
            .unwrap()
            .expect("free once the last check ended");
        assert!(claim_in(&dir).unwrap().is_none());
        drop(first);
        assert!(claim_in(&dir).unwrap().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    const HOLDER_DIR: &str = "GTOPEN_TEST_HANDS_LOCK_DIR";

    /// Not a test of its own: the other program of the test below. It takes
    /// the lock, says so, and waits to be killed.
    #[test]
    #[ignore]
    fn the_other_program_holds_the_lock() {
        let Ok(dir) = std::env::var(HOLDER_DIR) else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let _lock = claim_in(&dir).unwrap().expect("the folder is free");
        std::fs::write(dir.join("held"), "").unwrap();
        std::thread::sleep(std::time::Duration::from_secs(120));
    }

    /// Two programs for real: while another process holds the lock this one
    /// is refused, and when that process is killed mid-check (no clean-up of
    /// any kind) the folder is free again at once.
    #[test]
    fn another_program_is_refused_and_a_killed_one_leaves_no_lock() {
        let dir = lock_dir("two");
        let mut other = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "hands::tests::the_other_program_holds_the_lock",
                "--ignored",
            ])
            .env(HOLDER_DIR, &dir)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let t0 = std::time::Instant::now();
        while !dir.join("held").exists() {
            assert!(
                t0.elapsed().as_secs() < 60 && other.try_wait().unwrap().is_none(),
                "the other program never took the lock"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(claim_in(&dir).unwrap().is_none());
        other.kill().unwrap();
        other.wait().unwrap();
        assert!(claim_in(&dir).unwrap().is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_names_are_plain_file_names() {
        assert_eq!(
            doc_path("CoinPoker NL100 6 Dec").unwrap(),
            hands_dir().join("CoinPoker NL100 6 Dec.json")
        );
        assert_eq!(
            doc_path("../../etc/passwd").unwrap(),
            hands_dir().join("etcpasswd.json")
        );
        assert!(doc_path("  ..  ").is_err());
        for bad in [
            "CON", "con", "PRN", "AUX", "NUL", "COM1", "COM9", "LPT1", "LPT9",
        ] {
            assert!(doc_path(bad).is_err(), "{bad}");
        }
        assert!(doc_path(&"a".repeat(81)).is_err());
        assert!(doc_path(&"a".repeat(80)).is_ok());
        assert_eq!(
            flops_path(&doc_path("a").unwrap()),
            hands_dir().join("a.flops.json")
        );
    }

    pub(super) fn job(steps: serde_json::Value, hero: usize, combo: &str) -> HandJob {
        serde_json::from_value(serde_json::json!({
            "id": "1",
            "hero": hero,
            "combo": combo,
            "steps": steps,
            "spot": {
                "board": "Ks7d2c",
                "range_oop": "AA-22,AKs-A2s,KQs-K9s,QJs,JTs,AKo-ATo,KQo",
                "range_ip": "AA-22,AKs-A2s,KQs-K9s,QJs,JTs,T9s,98s,AKo-ATo,KQo,KJo",
                "starting_pot": 6.0,
                "effective_stack": 20.0,
                "oop": [{"bet": "50", "raise": "a", "donk": ""},
                        {"bet": "75", "raise": "a", "donk": ""},
                        {"bet": "75", "raise": "a", "donk": ""}],
                "ip": [{"bet": "50", "raise": "a", "donk": ""},
                       {"bet": "75", "raise": "a", "donk": ""},
                       {"bet": "75", "raise": "a", "donk": ""}],
            },
        }))
        .unwrap()
    }

    /// A whole job on a small tree: a fold of top set on the river must cost
    /// chips, a line the solve plays must cost next to nothing, and a
    /// decision keeps what Browse needs to open it.
    #[test]
    fn a_chart_cell_and_a_kind_are_one_number_each() {
        let c = |s: &str| solver::cards::parse_cards(s).unwrap();
        let cell = |s: &str| {
            let h = c(s);
            chart_cell(h[0], h[1])
        };
        // pairs on the diagonal, suited hands high card first, offsuit low first
        assert_eq!(cell("2c2d"), 0);
        assert_eq!(cell("AsAh"), 13 * 12 + 12);
        assert_eq!(cell("AsKs"), 13 * 12 + 11);
        assert_eq!(cell("KsAs"), 13 * 12 + 11);
        assert_eq!(cell("AsKh"), 13 * 11 + 12);
        assert_eq!(cell("7d2c"), 5);
        let board = c("8s7dJh2h");
        let kind = |s: &str| {
            let h = c(s);
            let k = kind_of(&board, h[0], h[1], false) as usize;
            (solver::report::MADE[k / 8], solver::report::DRAW[k % 8])
        };
        // the same hand in other suits is a kind of its own
        let h = c("JdTs");
        assert_eq!(
            kind_of(&board, h[0], h[1], true),
            solver::reasons::SAME_HAND
        );
        assert_eq!(kind("JsTc"), ("top_pair", "gutshot"));
        assert_eq!(kind("8h3h"), ("second_pair", "fd"));
        assert_eq!(kind("7c6c"), ("third_pair", "no_draw"));
    }

    #[test]
    fn a_hand_is_solved_and_walked() {
        let stop = AtomicBool::new(false);
        // first to act with a set of kings: check, call the flop bet, check
        // the turn through, then fold to the river bet
        let steps = serde_json::json!([
            {"kind": "action", "who": 0, "action": "check"},
            {"kind": "action", "who": 1, "action": "bet", "to": 3.0},
            {"kind": "action", "who": 0, "action": "call"},
            {"kind": "card", "card": "5h"},
            {"kind": "action", "who": 0, "action": "check"},
            {"kind": "action", "who": 1, "action": "check"},
            {"kind": "card", "card": "9s"},
            {"kind": "action", "who": 0, "action": "check"},
            {"kind": "action", "who": 1, "action": "bet", "to": 9.0},
            {"kind": "action", "who": 0, "action": "fold"},
        ]);
        let job = job(steps, 0, "KhKd");
        check_job(&job).unwrap();
        let out = match run_job(
            &stop,
            &job,
            300,
            0.5,
            4000.0,
            false,
            &share::ShareState::default(),
        ) {
            Ok(v) => v,
            Err(JobErr::Failed(e) | JobErr::Left(e) | JobErr::NoCard(e)) => panic!("{e}"),
            Err(JobErr::Stopped) => panic!("stopped"),
        };
        assert_eq!(out["ok"], true);
        let decisions = out["decisions"].as_array().unwrap();
        // every decision of the user up to where the walk ended
        assert!(!decisions.is_empty());
        let mut seen_why = 0;
        for d in decisions {
            let na = d["actions"].as_array().unwrap().len();
            assert_eq!(d["freqs"].as_array().unwrap().len(), na);
            assert_eq!(d["evs"].as_array().unwrap().len(), na);
            assert!(d["loss"].as_f64().unwrap() >= 0.0);
            assert!(d["path"].is_array());
            // the pot odds' numbers: the cards' equity, and per action how
            // often the other player folds to it (a bet or raise only)
            let eq = d["eq"].as_f64().unwrap();
            assert!((0.0..=1.0).contains(&eq), "{d}");
            let folds = d["folds"].as_array().unwrap();
            assert_eq!(folds.len(), na);
            for (a, f) in folds.iter().enumerate() {
                let loud = matches!(d["actions"][a]["kind"].as_str(), Some("bet" | "raise"));
                let solved = a as u64 == d["chosen"].as_u64().unwrap()
                    || d["freqs"][a].as_f64().unwrap() >= PLAYED as f64;
                if loud && solved {
                    assert!((0.0..=1.0).contains(&f.as_f64().unwrap()), "{d}");
                } else {
                    assert!(f.is_null(), "{d}");
                }
            }
            // WHY: the parts add up to the bet's value less the check's, and
            // each part's hands add up to the part
            let why = &d["why"];
            let chosen = d["chosen"].as_u64().unwrap() as usize;
            if d["actions"][chosen]["kind"] == "fold" {
                assert_eq!(why["none"], "fold");
            }
            if let Some(parts) = why["parts"].as_array() {
                let (base, target) = (
                    why["base"].as_u64().unwrap() as usize,
                    why["target"].as_u64().unwrap() as usize,
                );
                assert!(matches!(
                    d["actions"][base]["kind"].as_str(),
                    Some("check" | "call")
                ));
                assert!(matches!(
                    d["actions"][target]["kind"].as_str(),
                    Some("bet" | "raise")
                ));
                let sum: f64 = parts.iter().map(|x| x.as_f64().unwrap()).sum();
                let gap = d["evs"][target].as_f64().unwrap() - d["evs"][base].as_f64().unwrap();
                assert!((sum - gap).abs() < 0.01, "{sum} vs {gap}: {d}");
                assert!((why["gain"].as_f64().unwrap() - gap).abs() < 0.01);
                assert_eq!(parts.len(), solver::reasons::PARTS.len());
                for (k, part) in parts.iter().enumerate() {
                    let from: f64 = why["who"][k]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|g| g[1].as_f64().unwrap())
                        .sum();
                    assert!((from - part.as_f64().unwrap()).abs() < 0.01, "{d}");
                }
                seen_why += 1;
            } else {
                assert!(why["none"].is_string(), "{d}");
            }
            // the user's action against every other choice: each split is
            // about the action taken, explains the louder of the two and adds
            // up to what the solve says the two are worth
            for w in d["whys"].as_array().unwrap() {
                let (base, target) = (
                    w["base"].as_u64().unwrap() as usize,
                    w["target"].as_u64().unwrap() as usize,
                );
                assert!(base < target && (base == chosen || target == chosen), "{d}");
                let sum: f64 = w["parts"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|x| x.as_f64().unwrap())
                    .sum();
                let gap = d["evs"][target].as_f64().unwrap() - d["evs"][base].as_f64().unwrap();
                assert!((sum - gap).abs() < 0.01, "{sum} vs {gap}: {d}");
                assert_eq!(
                    w["closes"],
                    d["actions"][target]["kind"] == "call",
                    "only a call ends the betting: {d}"
                );
                // which hands each part comes from: per kind of hand an
                // amount (thousandths of a bb) that adds up to the part, and
                // a share of the other player's range no bigger than the
                // kind is there; the chart cells hold the same shares
                let opp = &d["opp"];
                let flat = |v: &serde_json::Value| -> Vec<i64> {
                    v.as_array()
                        .unwrap()
                        .iter()
                        .map(|x| x.as_i64().unwrap())
                        .collect()
                };
                let (held, cells) = (flat(&opp["kinds"]), flat(&opp["cells"]));
                let all: i64 = held.chunks(3).map(|k| k[1] + k[2]).sum();
                assert!(
                    (all - 10_000).abs() <= 30,
                    "the kinds are the whole range: {d}"
                );
                let all: i64 = cells.chunks(2).map(|c| c[1]).sum();
                assert!(
                    (all - 10_000).abs() <= 60,
                    "the cells are the whole range: {d}"
                );
                let from = w["from"].as_array().unwrap();
                assert_eq!(from.len(), solver::reasons::PARTS.len());
                for (k, f) in from.iter().enumerate() {
                    let part = w["parts"][k].as_f64().unwrap();
                    if f.as_array().unwrap().is_empty() {
                        assert!(
                            part.abs() < 0.002,
                            "{} has no hands: {d}",
                            solver::reasons::PARTS[k]
                        );
                        continue;
                    }
                    let (kinds, chart) = (flat(&f[0]), flat(&f[1]));
                    let sum: i64 = kinds.chunks(3).map(|x| x[1]).sum();
                    assert!(
                        (sum as f64 / 1e3 - part).abs() < 0.02,
                        "{sum} vs {part}: {d}"
                    );
                    for x in kinds.chunks(3) {
                        let of = held.chunks(3).find(|h| h[0] == x[0]).unwrap();
                        assert!(x[2] <= of[1] + of[2] + 2, "more than the kind holds: {d}");
                    }
                    let (a, b): (i64, i64) = (
                        kinds.chunks(3).map(|x| x[2]).sum(),
                        chart.chunks(2).map(|x| x[1]).sum(),
                    );
                    assert!((a - b).abs() <= 60, "kinds {a} vs cells {b}: {d}");
                    // the raises among them are some of them
                    let raises = f[2].as_i64().unwrap();
                    assert!((0..=a + 2).contains(&raises), "{raises} of {a}: {d}");
                    for x in chart.chunks(2) {
                        assert!((0..169).contains(&x[0]));
                        let of = cells.chunks(2).find(|c| c[0] == x[0]).unwrap();
                        assert!(x[1] <= of[1] + 2, "more than the cell holds: {d}");
                    }
                }
            }
            // the bet against the check is in `whys` with its hands: `why`
            // does not carry them a second time
            assert!(why.get("from").is_none(), "{d}");
        }
        assert!(seen_why > 0, "no decision of this hand got a WHY: {out}");
        assert_eq!(decisions[0]["street"], 0);
        assert_eq!(decisions[0]["path"].as_array().unwrap().len(), 0);
        if out["cut"].is_null() {
            let last = decisions.last().unwrap();
            assert_eq!(last["street"], 2);
            let fold = last["chosen"].as_u64().unwrap() as usize;
            assert_eq!(last["actions"][fold]["kind"], "fold");
            // top set folding to a 75% bet gives up at least the pot it faced
            assert!(last["loss"].as_f64().unwrap() > 5.0, "{last}");
            // and the fold is explained: what the call earns over it
            let call = last["whys"]
                .as_array()
                .unwrap()
                .iter()
                .find(|w| w["base"] == fold as u64 && w["closes"] == true)
                .unwrap_or_else(|| panic!("no call against the fold: {last}"));
            assert!(call["gain"].as_f64().unwrap() > 5.0, "{last}");
            // a river call ends the hand, so the cards get all of their
            // equity: what the call is worth is that share of the pot with
            // the call in it, less the call (the page's EQR is then 100%)
            let call_at = last["actions"]
                .as_array()
                .unwrap()
                .iter()
                .position(|a| a["kind"] == "call")
                .unwrap();
            let (pot, to_call) = (last["pot"].as_f64().unwrap(), 9.0);
            let worth =
                last["evs"][call_at].as_f64().unwrap() - last["evs"][fold].as_f64().unwrap();
            let share = (worth + to_call) / (pot + to_call);
            let eq = last["eq"].as_f64().unwrap();
            assert!((share - eq).abs() < 0.01, "{share} vs {eq}: {last}");
        }
    }

    /// A play of the other player that their range does not make ends the
    /// walk, and the cut keeps the user's equity against everything they
    /// held before it: here a fold by a range that is top set alone.
    #[test]
    fn a_cut_by_the_other_player_keeps_the_users_equity() {
        let stop = AtomicBool::new(false);
        let steps = serde_json::json!([
            {"kind": "action", "who": 0, "action": "bet", "to": 3.0},
            {"kind": "action", "who": 1, "action": "fold"},
        ]);
        let mut job = job(steps, 0, "7h7c");
        job.spot.range_ip = "KK".into();
        let Ok(out) = run_job(
            &stop,
            &job,
            200,
            0.5,
            4000.0,
            false,
            &share::ShareState::default(),
        ) else {
            panic!("the hand was not solved");
        };
        // the user's own bet is checked, the fold of a set is not a solved play
        assert_eq!(out["decisions"].as_array().unwrap().len(), 1, "{out}");
        let cut = &out["cut"];
        assert_eq!(cut["who"], "other", "{out}");
        assert_eq!(cut["action"], "Fold", "{out}");
        assert!(cut["freq"].as_f64().unwrap() < PLAYED as f64, "{out}");
        // a set of sevens against a set of kings wins with the last seven
        // alone: one card of 43 on the turn or the river
        let eq = cut["eq"].as_f64().unwrap();
        assert!((0.03..0.06).contains(&eq), "{eq}: {out}");
    }

    /// A tournament hand keeps what its chips are worth: a call of an all-in
    /// brings the cards' equity of what the pot is worth, less what the call
    /// costs (ODDS in the page adds up with these). So does a bet that the
    /// solve hardly makes, where the check ends. In a cash hand chips are all
    /// there is.
    #[test]
    fn a_tournament_hand_keeps_what_its_chips_are_worth() {
        let run = |job: &HandJob| {
            let (stop, share) = (AtomicBool::new(false), share::ShareState::default());
            run_job(&stop, job, 120, 1.0, 4000.0, false, &share)
                .unwrap_or_else(|_| panic!("the hand was not solved"))
        };
        let played = |hero: &str, ranges: [&str; 2], steps, payouts| {
            let mut job = job(steps, 0, hero);
            let spot = &mut job.spot;
            [spot.range_oop, spot.range_ip] = ranges.map(String::from);
            for side in [&mut spot.oop, &mut spot.ip] {
                side[0].bet = "a".into();
            }
            (spot.effective_stack, spot.icm) = (9.0, payouts);
            job
        };
        let icm = || {
            serde_json::from_value(serde_json::json!({
                "payouts": [50.0, 30.0, 20.0], "others": [4.0, 30.0], "behind": [9.0, 25.0],
            }))
            .unwrap()
        };
        let num = |v: &serde_json::Value| v.as_f64().unwrap_or_else(|| panic!("{v}"));
        // queens call an all-in of 9 into 6
        let steps = serde_json::json!([
            {"kind": "action", "who": 0, "action": "check"},
            {"kind": "action", "who": 1, "action": "bet", "to": 9.0},
            {"kind": "action", "who": 0, "action": "call"},
        ]);
        let wide = [
            "AA,QQ,JJ,TT,99,AKs,A5s",
            "AA,QQ,JJ,88,AKs,KQs,QJs,JTs,T9s,65s",
        ];
        let out = run(&played("QhQd", wide, steps.clone(), icm()));
        let d = &out["decisions"][1];
        assert_eq!(d["actions"][1]["kind"], "call", "{out}");
        let prices = &d["prices"];
        assert!(prices["actions"][0].is_null(), "a fold costs nothing: {d}");
        let [cost, worth] = [0, 1].map(|i| num(&prices["actions"][1][i]));
        // 9 to call into 15: more than 37.5% with these payouts
        assert!(cost / worth > 0.39, "{cost} of {worth}: {d}");
        let gain = num(&d["evs"][1]) - num(&d["evs"][0]);
        let (got, eq) = ((gain + cost) / worth, num(&d["eq"]));
        assert!((got - eq).abs() < 0.02, "{got} vs {eq}: {d}");
        // the all-in as the player who made it sees it: 9 to win 6
        let [cost, worth] = [0, 1].map(|i| num(&prices["faced"][i]));
        assert!(cost / worth > 0.6, "{cost} of {worth}: {d}");
        // nothing was bet when the user checked
        let first = &out["decisions"][0]["prices"];
        assert!(
            first["actions"][0].is_null() && first["faced"].is_null(),
            "{first}"
        );
        assert!(first["actions"][1].is_array(), "{first}");

        let cash = run(&played("QhQd", wide, steps.clone(), None));
        assert!(!cash["decisions"].as_array().unwrap().is_empty());
        for d in cash["decisions"].as_array().unwrap() {
            assert_eq!(d.get("prices"), Some(&serde_json::Value::Null), "{d}");
        }

        // four-three suited never bets against sets of kings
        let out = run(&played("KhKd", ["KK", "4h3h"], steps, icm()));
        assert_eq!(out["decisions"].as_array().unwrap().len(), 1, "{out}");
        let cut = &out["cut"];
        assert_eq!(cut["who"], "other", "{out}");
        assert!(cut["prices"]["actions"][1].is_array(), "{cut}");
        assert!(cut["prices"]["faced"].is_array(), "{cut}");
    }

    /// The user's own bet is explained whatever the solve thinks of it: a
    /// bet the range hardly makes is solved on first (`aside`), and then
    /// both the bet and the check have a solved line to compare.
    #[test]
    fn the_users_own_bet_gets_its_why() {
        let stop = AtomicBool::new(false);
        // first to act with bottom set: a bet on the flop, called
        let steps = serde_json::json!([
            {"kind": "action", "who": 0, "action": "bet", "to": 3.0},
            {"kind": "action", "who": 1, "action": "call"},
        ]);
        let job = job(steps, 0, "2h2d");
        let Ok(out) = run_job(
            &stop,
            &job,
            200,
            0.5,
            4000.0,
            false,
            &share::ShareState::default(),
        ) else {
            panic!("the hand was not solved");
        };
        let d = &out["decisions"][0];
        let why = &d["why"];
        let bet = d["chosen"].as_u64().unwrap();
        assert_eq!(d["actions"][bet as usize]["kind"], "bet");
        if d["aside"] == true {
            assert!(why["parts"].is_array(), "{d}");
        }
        // SIZES is for the river alone
        assert!(d["sizes"].is_null(), "{d}");
        match why["none"].as_str() {
            // the range hardly ever checks: no solved check to compare with
            Some(none) => assert_eq!(none, "range", "{d}"),
            None => {
                assert_eq!(why["target"].as_u64(), Some(bet));
                assert_eq!(why["river"], false);
            }
        }
    }

    /// A river with a bet to make keeps what every size would have earned,
    /// worked out from the flop's solve: the check and the user's own size
    /// are worth there what the flop's solve says they are.
    #[test]
    fn a_river_bet_is_compared_with_other_sizes() {
        let stop = AtomicBool::new(false);
        let steps = serde_json::json!([
            {"kind": "action", "who": 0, "action": "check"},
            {"kind": "action", "who": 1, "action": "check"},
            {"kind": "card", "card": "5h"},
            {"kind": "action", "who": 0, "action": "check"},
            {"kind": "action", "who": 1, "action": "check"},
            {"kind": "card", "card": "9s"},
            {"kind": "action", "who": 0, "action": "check"},
            {"kind": "action", "who": 1, "action": "bet", "to": 4.5},
            {"kind": "action", "who": 0, "action": "fold"},
        ]);
        let job = job(steps, 1, "KhQh");
        let Ok(out) = run_job(
            &stop,
            &job,
            400,
            0.1,
            4000.0,
            false,
            &share::ShareState::default(),
        ) else {
            panic!("the hand was not solved");
        };
        let decisions = out["decisions"].as_array().unwrap();
        assert!(decisions[..2].iter().all(|d| d["sizes"].is_null()), "{out}");
        let river = &decisions[2];
        let sizes = &river["sizes"];
        let you = sizes["you"].as_u64().unwrap() as usize;
        let mine = &sizes["rows"][you - 1];
        assert_eq!(mine["to"], 4.5, "{sizes}");
        let near = |a: &serde_json::Value, b: &serde_json::Value| {
            let (a, b) = (a.as_f64().unwrap(), b.as_f64().unwrap());
            assert!((a - b).abs() < 0.03 * 6.0, "{a} vs {b}: {river}");
        };
        near(&sizes["check"], &river["evs"][0]);
        near(&mine["ev"], &river["evs"][1]);
    }

    /// Solving a checked hand's flop again, on a file as an older check left
    /// it: only a success may take the place of what was checked.
    #[test]
    fn a_checked_hand_keeps_its_check_until_another_succeeds() {
        let dir = lock_dir("refresh");
        let doc = dir.join("a.json");
        // WHY of rules 2, with no sign of anything else wrong
        let old = serde_json::json!({
            "ok": true, "exploit_pct": 0.29, "cut": null,
            "decisions": [{"street": 0, "chosen": 1, "loss": 0.4, "whys": [
                {"v": 2, "base": 0, "target": 1, "parts": [{"part": "draw", "ev": 0.2}]},
            ]}],
        });
        let too_big = serde_json::json!({"ok": false, "left": "gpu", "error": "no room"});
        let failed = serde_json::json!({"ok": false, "error": "the tree is too large"});
        let new = serde_json::json!({"ok": true, "exploit_pct": 0.28, "decisions": []});
        // each step reads the file and writes it back, as a run does
        let file = |id: &str, result: &serde_json::Value| {
            let mut results = read_results(&doc);
            let kept = keep_result(&mut results, id, result.clone());
            write_atomic(
                &flops_path(&doc),
                &serde_json::json!({ "results": results }),
            )
            .unwrap();
            (kept, read_results(&doc)[id].clone())
        };
        let with = |note: serde_json::Value| {
            let mut v = old.clone();
            v["refresh_failed"] = note;
            v
        };
        assert_eq!(file("1", &old), (false, old.clone()));

        // left out, then an error: the check stays, the last failure beside it
        let note = serde_json::json!({"left": "gpu", "error": "no room"});
        assert_eq!(file("1", &too_big), (true, with(note)));
        let note = serde_json::json!({"error": "the tree is too large"});
        assert_eq!(file("1", &failed), (true, with(note)));
        // a success takes its place, and the failure goes with it
        assert_eq!(file("1", &new), (false, new.clone()));

        // a hand that was never solved says why, as before
        assert_eq!(file("2", &too_big), (false, too_big.clone()));
        assert_eq!(file("2", &failed), (false, failed.clone()));
        assert_eq!(file("2", &new), (false, new.clone()));
        assert_eq!(read_results(&doc)["1"], new, "the other hand is untouched");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gpu_only_tells_a_big_flop_from_a_card_that_cannot_be_used() {
        // no card answers: the run ends
        assert!(matches!(
            card_verdict(6_000.0, None, "x"),
            JobErr::NoCard(_)
        ));
        // more than the card holds: this flop is left out, the run goes on
        match card_verdict(40_000.0, Some((30_000, 32_000)), "x") {
            JobErr::Left(why) => assert_eq!(
                why,
                "This flop needs about 40.0 GB on the graphics card, and 30.0 GB of its 32 GB are free."
            ),
            _ => panic!("a flop bigger than the card is left out"),
        }
        // just too big: the two amounts never read the same
        match card_verdict(30_040.0, Some((30_000, 32_000)), "x") {
            JobErr::Left(why) => {
                assert!(why.contains("30.1 GB") && why.contains("30.0 GB"), "{why}")
            }
            _ => panic!("a flop bigger than the card is left out"),
        }
        // it would fit the card, but not what other programs leave free now
        assert!(matches!(
            card_verdict(25_000.0, Some((22_000, 32_000)), "x"),
            JobErr::Left(_)
        ));
        assert!(matches!(
            card_verdict(15_000.0, Some((22_000, 32_000)), "x"),
            JobErr::Left(_)
        ));
        // a card with nothing free (full, or a stopped driver that says 0):
        // the run ends, or every flop after it would be left out too
        match card_verdict(6_000.0, Some((0, 32_000)), "out of memory") {
            JobErr::NoCard(why) => assert_eq!(
                why,
                "The graphics card has no room for a flop (0.0 GB of its 32 GB are free)."
            ),
            _ => panic!("a card that cannot be used ends the run"),
        }
        // plenty of room and it still failed: the card, not the flop
        match card_verdict(6_000.0, Some((22_000, 32_000)), "driver error") {
            JobErr::NoCard(why) => assert_eq!(
                why,
                "The graphics card could not take a flop of about 6.0 GB (22.0 GB of its 32 GB are free; driver error)."
            ),
            _ => panic!("a small flop that fails on a roomy card ends the run"),
        }
    }

    #[test]
    fn the_flop_on_the_solver_says_how_close_it_is_and_how_long_it_still_takes() {
        let (stop, share) = (Arc::default(), share::ShareState::default());
        let check = Check {
            stop: &stop,
            max_iterations: 1000,
            target: 0.3,
            cap_mb: 4000.0,
            gpu_only: false,
            share: &share,
            seen: &|_, _| {},
            batch: None,
        };
        let wait = || std::thread::sleep(std::time::Duration::from_millis(5));
        for (three, rounds) in [(false, [20, 40, 60]), (true, [10, 30, 50])] {
            let hands = HandsState::default();
            lock_unpoisoned(&hands.status).running = true;
            let says = || {
                let st = hands.told();
                (st.flop_pct, st.flop_left.is_some())
            };
            assert_eq!(says(), (None, false));
            *lock_unpoisoned(&hands.clock) = Some(FlopClock::of(&check, three, &stop));
            assert_eq!(says(), (None, false), "no check yet");
            let saw = |round, pct| {
                wait();
                lock_unpoisoned(&hands.clock)
                    .as_mut()
                    .unwrap()
                    .saw(round, pct);
            };
            saw(rounds[0], 4.0);
            assert_eq!(says(), (Some(4.0), false), "one check says nothing");
            saw(rounds[1], 2.0);
            assert_eq!(says(), (Some(2.0), true));
            let told = hands.told();
            assert!((0.0..60.0).contains(&told.flop_left.unwrap()), "{told:?}");
            // another program on this folder reads it, too
            let there = read_mark(&mark_of(100, 50_000, &told), 200, 51_000).unwrap();
            assert_eq!(there.flop_pct, Some(2.0));
            assert_eq!(there.flop_left, told.flop_left);
            assert_eq!(there.flop_goal, Some(if three { 0.5 } else { 0.3 }));
            // the card gave up, and the processor began again
            saw(rounds[0], 6.0);
            assert_eq!(says(), (Some(6.0), false));
            saw(rounds[1], 3.0);
            saw(rounds[2], 2.0);
            assert_eq!(says(), (Some(2.0), true));
            // it is there, and is being read
            *lock_unpoisoned(&hands.clock) = None;
            assert_eq!(says(), (None, false));
        }
    }

    #[test]
    fn the_quickest_first_order_is_by_size_and_keeps_the_file_order_in_ties() {
        assert_eq!(solve_order(&[false; 4], None), [0, 1, 2, 3]);
        let sizes = [9.0, 2.0, 9.0, 0.0, 2.0];
        assert_eq!(solve_order(&[false; 5], Some(&sizes)), [3, 1, 4, 0, 2]);
        assert!(solve_order(&[], Some(&[])).is_empty());
    }

    #[test]
    fn flops_of_three_come_after_all_of_two() {
        let three = [true, false, true, false, false];
        assert_eq!(solve_order(&three, None), [1, 3, 4, 0, 2]);
        let sizes = [1.0, 9.0, 0.0, 2.0, 5.0];
        assert_eq!(solve_order(&three, Some(&sizes)), [3, 4, 1, 2, 0]);
    }

    #[test]
    fn flops_are_sized_up_and_a_deeper_one_is_bigger() {
        let shallow = job(serde_json::json!([]), 0, "AsKs");
        let mut deep = job(serde_json::json!([]), 0, "AsKs");
        deep.spot.effective_stack = 60.0;
        let mut broken = job(serde_json::json!([]), 0, "AsKs");
        broken.spot.board = "KsKs2c".into();
        let seen = std::sync::atomic::AtomicUsize::new(0);
        let stop = AtomicBool::new(false);
        let jobs = [deep, shallow, broken].map(|job| Job::Two(Box::new(job)));
        let sizes = size_up(&jobs, &stop, 4_000.0, &|k| {
            seen.fetch_max(k, Ordering::Relaxed);
        })
        .expect("not stopped");
        assert_eq!(seen.load(Ordering::Relaxed), 3);
        assert!(sizes[1] > 0.0 && sizes[0] > sizes[1], "{sizes:?}");
        assert_eq!(sizes[2], 0.0, "a flop that cannot be built is sized 0");
        assert_eq!(solve_order(&[false; 3], Some(&sizes)), [2, 1, 0]);
        // stopped: no sizes
        stop.store(true, Ordering::Relaxed);
        assert!(size_up(&jobs[..1], &stop, 4_000.0, &|_| {}).is_none());
    }

    /// The page leaves "GPU only" out where this says false.
    #[tokio::test]
    async fn the_list_says_whether_a_card_can_be_used() {
        assert_eq!(list().await.0["card"], cfg!(feature = "card"));
    }

    #[test]
    fn a_run_request_takes_the_order_and_gpu_only() {
        let plain: RunRequest =
            serde_json::from_value(serde_json::json!({"name": "a", "jobs": []})).unwrap();
        assert!(plain.order == Order::File && !plain.gpu_only);
        let asked: RunRequest = serde_json::from_value(
            serde_json::json!({"name": "a", "jobs": [], "order": "quickest", "gpu_only": true}),
        )
        .unwrap();
        assert!(asked.order == Order::Quickest && asked.gpu_only);
        assert!(serde_json::from_value::<RunRequest>(
            serde_json::json!({"name": "a", "jobs": [], "order": "biggest"})
        )
        .is_err());
    }

    #[test]
    fn a_job_that_does_not_fit_is_refused_before_it_runs() {
        let steps = serde_json::json!([{"kind": "action", "who": 2, "action": "check"}]);
        assert!(check_job(&job(steps, 0, "KhKd")).is_err());
        assert!(check_job(&job(serde_json::json!([]), 3, "KhKd")).is_err());
        let mut turn = job(serde_json::json!([]), 0, "KhKd");
        turn.spot.board = "Ks7d2c5h".into();
        assert!(check_job(&turn).is_err());
        // bad or overlapping combo / dealt cards
        assert!(check_job(&job(serde_json::json!([]), 0, "")).is_err());
        assert!(check_job(&job(serde_json::json!([]), 0, "Kh")).is_err());
        assert!(check_job(&job(serde_json::json!([]), 0, "KhKh")).is_err());
        assert!(check_job(&job(serde_json::json!([]), 0, "KsAh")).is_err());
        let turn_overlap = serde_json::json!([{"kind": "card", "card": "5h"}]);
        assert!(check_job(&job(turn_overlap, 0, "5hAh")).is_err());
        let board_overlap = serde_json::json!([{"kind": "card", "card": "Ks"}]);
        assert!(check_job(&job(board_overlap, 0, "KhKd")).is_err());
        let dup_card = serde_json::json!([
            {"kind": "card", "card": "5h"},
            {"kind": "card", "card": "5h"},
        ]);
        assert!(check_job(&job(dup_card, 0, "KhKd")).is_err());
    }

    #[test]
    fn fold_skips_aside_solve_and_play_sometimes_preserves_solved_check() {
        use solver::query::{HandEdit, LockMode};
        let spot_json = serde_json::json!({
            "board": "Ks7d2c",
            "range_oop": "AA,QQ",
            "range_ip": "KK,JJ",
            "starting_pot": 6.0,
            "effective_stack": 12.0,
            "oop": [
                {"bet": "33 100", "raise": "", "donk": ""},
                {"bet": "", "raise": "", "donk": ""},
                {"bet": "", "raise": "", "donk": ""},
            ],
            "ip": [
                {"bet": "", "raise": "", "donk": ""},
                {"bet": "", "raise": "", "donk": ""},
                {"bet": "", "raise": "", "donk": ""},
            ],
        });
        let make_job = |steps: serde_json::Value, hero: usize, combo: &str| -> HandJob {
            serde_json::from_value(serde_json::json!({
                "id": "t",
                "hero": hero,
                "combo": combo,
                "steps": steps,
                "spot": &spot_json,
            }))
            .unwrap()
        };
        let cfg = make_job(serde_json::json!([]), 0, "AhAd")
            .spot
            .to_spot_config()
            .unwrap();
        let mut solver = Solver::new(Arc::new(Spot::new(cfg).unwrap()));
        // Root: OOP has Check (8%, solved), Bet 33% (90%), Bet 100% (2%, unsolved)
        assert_eq!(solver.node_view(&[]).unwrap().actions.len(), 3);
        let root_edits = solver.spot.hands[0]
            .iter()
            .map(|h| HandEdit {
                combo: solver::combo_to_string(h.c1, h.c2),
                freqs: vec![0.08, 0.90, 0.02],
            })
            .collect();
        solver
            .lock_node(&[], LockMode::Hands { edits: root_edits }, "root".into())
            .unwrap();
        // Facing Bet 33%: IP has Fold (1% < PLAYED), Call (99%)
        let facing = [PathStep::Action { index: 1 }];
        assert_eq!(solver.node_view(&facing).unwrap().actions.len(), 2);
        let ip_edits = solver.spot.hands[1]
            .iter()
            .map(|h| HandEdit {
                combo: solver::combo_to_string(h.c1, h.c2),
                freqs: vec![0.01, 0.99],
            })
            .collect();
        solver
            .lock_node(&facing, LockMode::Hands { edits: ip_edits }, "ip".into())
            .unwrap();
        for _ in 0..20 {
            solver.iterate();
        }
        solver.ensure_symmetric();
        let stop = AtomicBool::new(false);

        // 1. Folding in a <5% range-fold spot skips play_sometimes completely
        let fold_job = make_job(
            serde_json::json!([
                {"kind": "action", "who": 0, "action": "bet", "to": 2.0},
                {"kind": "action", "who": 1, "action": "fold"},
            ]),
            1,
            "JhJd",
        );
        let mut s_fold = solver.fork().unwrap();
        let walked = walk_hand(&mut s_fold, &fold_job, 0.4, &stop, None)
            .unwrap()
            .unwrap();
        assert_eq!(walked.aside_rounds, 0);
        assert_eq!(walked.decisions.len(), 1);
        assert_eq!(walked.decisions[0]["aside"], false);
        assert!(walked.decisions[0]["freqs"][0].as_f64().unwrap() < PLAYED as f64);

        // 2. Calling with JJ (behind AA/QQ) when fold is <5% still measures loss against fold
        let call_job = make_job(
            serde_json::json!([
                {"kind": "action", "who": 0, "action": "bet", "to": 2.0},
                {"kind": "action", "who": 1, "action": "call"},
            ]),
            1,
            "JhJd",
        );
        let mut s_call = solver.fork().unwrap();
        let walked = walk_hand(&mut s_call, &call_job, 0.4, &stop, None)
            .unwrap()
            .unwrap();
        assert!(
            walked.decisions[0]["loss"].as_f64().unwrap() > 0.5,
            "{}",
            walked.decisions[0]
        );

        // 3. play_sometimes on Bet 100% halves Check from 8% to 4% (< PLAYED),
        //    yet Check stays solved for WHY and whys
        let bet_job = make_job(
            serde_json::json!([{"kind": "action", "who": 0, "action": "bet", "to": 6.0}]),
            0,
            "AhAd",
        );
        let mut s_bet = solver.fork().unwrap();
        let walked = walk_hand(&mut s_bet, &bet_job, 0.4, &stop, None)
            .unwrap()
            .unwrap();
        let d = &walked.decisions[0];
        assert_eq!(d["aside"], true);
        assert!(
            d["why"]["parts"].is_array(),
            "Check should stay solved: {d}"
        );
        assert_eq!(d["why"]["base"], 0);
        assert_eq!(d["why"]["target"], 2);
        let whys = d["whys"].as_array().unwrap();
        assert!(
            whys.iter().any(|w| w["base"] == 0 && w["target"] == 2),
            "whys missing Check vs Bet 100%: {d}"
        );
        assert!(
            whys.iter().any(|w| w["base"] == 1 && w["target"] == 2),
            "whys missing Bet 33% vs Bet 100%: {d}"
        );
    }

    /// Three hands one after the other and overlapped (pipeline.rs): the
    /// same results, a hand that cannot be solved among them.
    #[test]
    fn overlapped_hands_get_the_same_results() {
        let steps = serde_json::json!([
            {"kind": "action", "who": 0, "action": "check"},
            {"kind": "action", "who": 1, "action": "bet", "to": 4.5},
            {"kind": "action", "who": 0, "action": "call"},
        ]);
        let mut jobs: Vec<HandJob> = ["KhKd", "AhKh", "QhJh"]
            .iter()
            .map(|combo| job(steps.clone(), 0, combo))
            .collect();
        for (job, board) in jobs.iter_mut().zip(["Ks7d2c", "Ts9s4d", "8h8c3h"]) {
            job.spot.board = board.into();
            job.spot.effective_stack = 9.0;
            job.spot.max_raises = 1;
        }
        jobs[1].spot.range_oop = "not a range".into();
        let stop = AtomicBool::new(false);
        let share = share::ShareState::default();
        let mut all = Vec::new();
        for overlap in [false, true] {
            let (room, card) = (pipeline::Room::default(), pipeline::Card::new());
            let checks = Mutex::new(Vec::new());
            let check = Check {
                stop: &stop,
                max_iterations: 60,
                target: 0.5,
                cap_mb: 4000.0,
                gpu_only: false,
                share: &share,
                seen: &|round, pct| lock_unpoisoned(&checks).push((round, pct)),
                batch: overlap.then_some((&room, &card)),
            };
            let mut heard = Vec::new();
            pipeline::run(
                jobs.len(),
                overlap,
                |i| set_up_job(&check, &jobs[i]),
                |_, flop| card.alone(|| solve_job(&check, flop)),
                |i, flop| read_job(&check, &jobs[i], flop),
                |i, out| {
                    heard.push(match out {
                        Ok(mut v) => {
                            v.as_object_mut().unwrap().remove("seconds");
                            format!("{i}: {v}")
                        }
                        Err(JobErr::Failed(e)) => format!("{i} failed: {e}"),
                        Err(_) => panic!("hand {i}"),
                    });
                    true
                },
            );
            all.push(heard);
            // the two that were solved said how they were doing on the way
            let checks = checks.into_inner().unwrap();
            let last = |c: &&(u32, f64)| c.1 <= 0.5 || c.0 == 60;
            assert_eq!(checks.iter().filter(last).count(), 2, "{checks:?}");
        }
        assert_eq!(all[0].len(), 3);
        assert!(all[0][1].starts_with("1 failed"), "{}", all[0][1]);
        assert!(all[0] == all[1], "the results differ");
    }
}
