//! SHARE SOLVES: the switch that gives the flops a user studies to the
//! public pool of training data (off unless the user turns it on).
//!
//! What is shared is the user's OWN SOLVE, as it finished: the flop, the two
//! ranges, the pot, stacks and rake, the bet sizes it was solved with and
//! the solved values (`solver::share`, an example of the menu "own").
//! Nothing is solved a second time: the user asked for exactly that
//! (2026-12-11, "I just don't want users to have to be double-solving
//! everything"), and a pool of solves with many different bet sizes is worth
//! having beside the pool's own, which all use one menu. A batch of examples
//! goes to GTOpen's relay, which opens the pull request on the dataset, so a
//! user needs no account anywhere. The pool's validator checks every file
//! before it is merged, an own solve by solving its stored bet sizes again.
//!
//! Only ranges a GTOpen solve produced are shared. Whenever the Lab hands a
//! flop to the postflop side (`/api/preflop/export`) the server keeps that
//! situation, and a solved spot is shared only when its ranges, pot and
//! stack are exactly those of a kept one: a range somebody typed, pasted or
//! edited never matches. Charts have their own export and are never kept.
//! And only a plain solve is shared: no locks, no player model, no trust
//! dial, no tournament payouts, no side game, and accurate to 1% of the pot
//! or better.
//!
//! - a postflop solve that finishes on a flop shares that solve;
//! - a report shares each flop it solved (not a sweep, not one against a
//!   villain);
//! - My Hands shares the solve of each hand's flop: the Lab's two ranges on
//!   the flop that was played, with that hand's pot, stacks and the bet
//!   sizes of its tree (the user chose this on a card, 2026-12-11). A hand
//!   whose cards had to be added to a range is left out. Nothing else of
//!   the hand leaves the PC: no cards, no actions, no turn or river.
//!
//! One option, off unless ticked (`Settings::pool`), brings the first
//! version's way back on top: each shared situation is ALSO solved once more
//! on the pool's fixed menu, by a worker, while nothing else wants the
//! solver (for My Hands on a new random flop).
//!
//! Everything lives in `saves/share/` (gitignored): `settings.json`,
//! `situations/<key>.json` (what the Lab exported), `inbox/` (written by
//! whichever GTOpen program saw it: one `.ex` file per finished solve to
//! share, one `.json` file per flop to solve on the pool's menu),
//! `queue.json` and `seen.txt` (the worker's list and what it has taken
//! before), `outbox/` (examples and sealed files that wait to be sent),
//! `sent/` (the last files sent, so a user can read exactly what left the
//! PC) and `stats.json`. Two GTOpen programs can run from one folder: only
//! the one holding `worker.lock` works the list and sends.

use std::{
    collections::{HashMap, HashSet},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use solver::{
    datagen::{self, ExampleRecord},
    share::{self as fmt, Situation, UserExample, UserHeader},
};

use super::*;

/// Where files are sent: GTOpen's relay (tools/datagen/relay). It opens the
/// pull request on the dataset, so nobody who shares needs a Hugging Face
/// account. Its address is published in a small file on GitHub
/// (`ADDRESS_URL`), read before a file is sent, so the relay can move to
/// another host without a new build of the app; `RELAY_URL` is the address
/// used while that file cannot be read. `GTOPEN_SHARE_RELAY` names another
/// relay outright (tests, a fork), `GTOPEN_SHARE_ADDRESS` another file.
const RELAY_URL: &str = "https://gtopen-solve-relay.onrender.com";
const ADDRESS_URL: &str =
    "https://raw.githubusercontent.com/MatthewPDingle/GTOpen/master/tools/datagen/relay/address.json";
/// How long a read address is used before the file is read again, and how
/// soon a failed read is tried again.
const ADDRESS_EVERY: Duration = Duration::from_secs(30 * 60);
const ADDRESS_AGAIN: Duration = Duration::from_secs(5 * 60);
/// Examples a file holds before it is sent while nothing more is waiting
/// (with flops still waiting it fills up to `solver::share::MAX_EXAMPLES`).
const BATCH: usize = 25;
/// Solved examples wait at most this long for a file to fill up.
const BATCH_WAIT: Duration = Duration::from_secs(20 * 60);
/// The worker looks at its list this often.
const TICK: Duration = Duration::from_secs(2);
/// A shared solve starts only after the solver has been free this long.
const QUIET: Duration = Duration::from_secs(8);
/// First pause after a failed send; doubles up to `RETRY_MAX`.
const RETRY: Duration = Duration::from_secs(5 * 60);
const RETRY_MAX: Duration = Duration::from_secs(60 * 60);
/// The worker's lock is rewritten every `LOCK_EVERY` and counts as held for
/// `LOCK_FRESH` after its last write.
const LOCK_EVERY: Duration = Duration::from_secs(4);
const LOCK_FRESH_MS: u64 = 20_000;
/// Situations kept (newest first out last) and sent files kept to read.
const MAX_SITUATIONS: usize = 1500;
const MAX_SENT_FILES: usize = 40;
/// Flops waiting at most; more are dropped, oldest kept.
const MAX_QUEUE: usize = 20_000;
/// Files that wait to be sent at most; finished solves past that are not
/// kept (a relay that stays away for weeks must not fill the disk).
const MAX_OUTBOX_FILES: usize = 150;
/// Without a graphics card a shared solve runs on the CPU only when its
/// tree is small (MB of solver data), so it never ties the PC up.
const CPU_MAX_MB: f64 = 700.0;
/// A public name: letters, digits, - and _, this many at most.
const NAME_MAX: usize = 32;

#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
#[serde(default)]
pub(crate) struct Settings {
    on: bool,
    /// Optional public name to be credited under; empty = anonymous.
    name: String,
    /// A random secret of this PC. The relay turns it into the short id at
    /// the end of the sender's folder, so nobody else can write into it.
    key: String,
    postflop: bool,
    reports: bool,
    hands: bool,
    /// Also solve each shared situation once more on the pool's own bet
    /// sizes (while nothing else wants the solver). Off unless ticked.
    pool: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            on: false,
            name: String::new(),
            key: String::new(),
            postflop: true,
            reports: true,
            hands: true,
            pool: false,
        }
    }
}

impl Settings {
    /// The sender's folder in the dataset: the name (or "anon") and a short
    /// id made from the key, as the relay works it out too.
    fn sender(&self) -> String {
        let name = if self.name.is_empty() {
            "anon"
        } else {
            &self.name
        };
        let id = solver::datagen_mix::sha256_hex(self.key.as_bytes());
        format!("{name}-{}", &id[..16])
    }
}

fn clean_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.chars().count() > NAME_MAX {
        return Err(format!("a name has {NAME_MAX} characters at most"));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("a name is letters, digits, - and _ only (no spaces)".into());
    }
    Ok(name.to_string())
}

/// 32 hex characters nobody can guess (the standard library's hash seeds
/// come from the operating system's random source).
fn new_key() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    for i in 0..2u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(now_ms() ^ i);
        h.write_u32(std::process::id());
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

/// One flop to share: a kept situation on a board.
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
struct Item {
    /// `Situation::key` as text (a 64-bit number does not survive JSON in
    /// every reader).
    key: String,
    board: String,
    source: String,
}

#[derive(Clone, Serialize, Deserialize, Default, Debug)]
#[serde(default)]
struct Stats {
    sent_examples: u64,
    sent_files: u64,
    /// Unix seconds of the last file sent.
    last_sent: u64,
    /// Flops left out because their tree does not fit this PC.
    too_big: u64,
}

/// What the page shows.
#[derive(Clone, Serialize, Default)]
pub(crate) struct ShareStatus {
    on: bool,
    name: String,
    /// The folder this PC's solves go to in the dataset.
    sender: String,
    postflop: bool,
    reports: bool,
    hands: bool,
    pool: bool,
    /// Flops still to solve on the pool's bet sizes (with `pool` only).
    waiting: usize,
    /// Solved examples not sent yet.
    ready: usize,
    sent_examples: u64,
    sent_files: u64,
    last_sent: u64,
    too_big: u64,
    /// The flop on the solver now ("" when none).
    solving: String,
    /// Why the last send failed ("" when it worked); it is tried again.
    error: String,
    /// Another GTOpen program on this PC works the list.
    elsewhere: bool,
}

#[derive(Default)]
struct Live {
    solving: String,
    error: String,
    waiting: usize,
    elsewhere: bool,
}

pub(crate) struct ShareState {
    dir: PathBuf,
    relay: String,
    /// The published address file, when the relay is not named outright,
    /// and what it last said: when it was read, and the address (`None`
    /// while the file says sharing is paused).
    address_file: Option<String>,
    address: Mutex<Option<(Instant, Option<String>)>>,
    /// Kept situations by key, and their keys oldest first.
    kept: Mutex<(HashMap<u64, Situation>, Vec<u64>)>,
    live: Mutex<Live>,
    /// Ends a shared solve at once: the user wants the solver.
    stop: Arc<AtomicBool>,
    on_solver: AtomicBool,
    last_busy: Mutex<Instant>,
    seq: std::sync::atomic::AtomicU64,
    /// Settings as last read, so the hooks do not read a file per call.
    settings: Mutex<Option<(SystemTime, Settings)>>,
    /// Relays that said they read this build's files (`relay_reads`).
    reads: Mutex<HashSet<String>>,
}

impl Default for ShareState {
    fn default() -> Self {
        let env = |name: &str| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
        let dir = PathBuf::from("saves/share");
        match env("GTOPEN_SHARE_RELAY") {
            Some(relay) => ShareState::at(dir, relay),
            None => ShareState::published(
                dir,
                env("GTOPEN_SHARE_ADDRESS").unwrap_or_else(|| ADDRESS_URL.to_string()),
            ),
        }
    }
}

fn write_atomic(path: &Path, text: &str) -> Result<(), String> {
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_extension(format!("tmp{}-{seq}", std::process::id()));
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

/// The files of `dir` with this extension, oldest name first.
fn files_of(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some(ext))
        .collect();
    out.sort();
    out
}

impl ShareState {
    /// The app's own state: the relay's address comes from the published
    /// file `source` (a web address, or a local file in tests).
    pub(crate) fn published(dir: PathBuf, source: String) -> Self {
        ShareState {
            address_file: Some(source),
            ..ShareState::at(dir, RELAY_URL.to_string())
        }
    }

    /// The relay to send to now, or `None` while the published file says
    /// sharing is paused. The file is read at most every `ADDRESS_EVERY`; a
    /// read that fails keeps the address known so far.
    fn relay_now(&self) -> Option<String> {
        let Some(source) = &self.address_file else {
            return Some(self.relay.clone());
        };
        let mut known = lock_unpoisoned(&self.address);
        if let Some((at, address)) = known.as_ref() {
            if Instant::now() < *at {
                return address.clone();
            }
        }
        let read = read_small(source, 30).and_then(|text| relay_address(&text));
        let (address, again) = match read {
            Ok(address) => (address, ADDRESS_EVERY),
            Err(_) => (
                known
                    .take()
                    .map_or_else(|| Some(self.relay.clone()), |(_, a)| a),
                ADDRESS_AGAIN,
            ),
        };
        *known = Some((Instant::now() + again, address.clone()));
        address
    }

    pub(crate) fn at(dir: PathBuf, relay: String) -> Self {
        ShareState {
            dir,
            relay: relay.trim_end_matches('/').to_string(),
            address_file: None,
            address: Mutex::new(None),
            kept: Mutex::new((HashMap::new(), Vec::new())),
            live: Mutex::new(Live::default()),
            stop: Arc::new(AtomicBool::new(false)),
            on_solver: AtomicBool::new(false),
            last_busy: Mutex::new(Instant::now()),
            seq: Default::default(),
            settings: Mutex::new(None),
            reads: Mutex::new(HashSet::new()),
        }
    }

    /// True while the switch is on.
    pub(crate) fn on(&self) -> bool {
        self.settings().on
    }

    /// True while a shared solve has the solver.
    pub(crate) fn on_solver(&self) -> bool {
        self.on_solver.load(Ordering::SeqCst)
    }

    #[cfg(test)]
    pub(crate) fn set_test_on_solver(&self, on: bool) {
        self.stop.store(false, Ordering::SeqCst);
        self.on_solver.store(on, Ordering::SeqCst);
    }

    #[cfg(test)]
    pub(crate) fn is_test_stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    fn settings_path(&self) -> PathBuf {
        self.dir.join("settings.json")
    }

    /// The settings on disk (either GTOpen program may have changed them),
    /// read again only when the file changed.
    pub(crate) fn settings(&self) -> Settings {
        let path = self.settings_path();
        let Ok(changed) = std::fs::metadata(&path).and_then(|m| m.modified()) else {
            return Settings::default();
        };
        let mut cache = lock_unpoisoned(&self.settings);
        match &*cache {
            Some((at, s)) if *at == changed => s.clone(),
            _ => {
                let s: Settings = read_json(&path).unwrap_or_default();
                *cache = Some((changed, s.clone()));
                s
            }
        }
    }

    fn save_settings(&self, s: &Settings) -> Result<(), String> {
        let text = serde_json::to_string_pretty(s).map_err(|e| e.to_string())?;
        write_atomic(&self.settings_path(), &text)?;
        *lock_unpoisoned(&self.settings) = None;
        Ok(())
    }

    fn situation_path(&self, key: u64) -> PathBuf {
        self.dir.join("situations").join(format!("{key:016x}.json"))
    }

    /// Keep a situation the Lab exported (this program and, through its
    /// file, the other one too).
    fn keep(&self, s: Situation) {
        let key = s.key();
        let path = self.situation_path(key);
        if !path.exists() {
            if let Ok(text) = serde_json::to_string(&s) {
                let _ = write_atomic(&path, &text);
            }
        }
        let mut kept = lock_unpoisoned(&self.kept);
        if kept.0.insert(key, s).is_none() {
            kept.1.push(key);
        }
        // the oldest go, in memory and on disk
        while kept.1.len() > MAX_SITUATIONS {
            let old = kept.1.remove(0);
            kept.0.remove(&old);
            let _ = std::fs::remove_file(self.situation_path(old));
        }
    }

    /// Situations on disk this program has not read yet (kept by an earlier
    /// run or by the other program).
    fn read_kept(&self) {
        let files = files_of(&self.dir.join("situations"), "json");
        let mut kept = lock_unpoisoned(&self.kept);
        for path in files {
            let Some(key) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| u64::from_str_radix(s, 16).ok())
            else {
                continue;
            };
            if kept.0.contains_key(&key) {
                continue;
            }
            if let Some(s) = read_json::<Situation>(&path).filter(|s| s.key() == key) {
                kept.0.insert(key, s);
                kept.1.push(key);
            }
        }
    }

    fn situation(&self, key: u64) -> Option<Situation> {
        if let Some(s) = lock_unpoisoned(&self.kept).0.get(&key) {
            return Some(s.clone());
        }
        let s = read_json::<Situation>(&self.situation_path(key)).filter(|s| s.key() == key)?;
        let mut kept = lock_unpoisoned(&self.kept);
        if kept.0.insert(key, s.clone()).is_none() {
            kept.1.push(key);
        }
        Some(s)
    }

    /// The kept situation a spot with these ranges, pot and stack was built
    /// from, if any: newest first, and the disk is read once more before
    /// giving up.
    fn find(&self, oop: &str, ip: &str, pot_bb: f64, stack_bb: f64) -> Option<(u64, Situation)> {
        let classes = |text: &str| fmt::class_weights(&Range::parse(text).ok()?);
        let (oop, ip) = (classes(oop)?, classes(ip)?);
        let look = || {
            let kept = lock_unpoisoned(&self.kept);
            kept.1.iter().rev().find_map(|k| {
                let s = &kept.0[k];
                s.matches(&oop, &ip, pot_bb, stack_bb)
                    .then(|| (*k, s.clone()))
            })
        };
        look().or_else(|| {
            self.read_kept();
            look()
        })
    }

    /// Put flops of one situation on the list (as small files any program
    /// may write; the worker takes them in).
    fn enqueue(&self, key: u64, boards: &[String], source: &str) {
        let dir = self.dir.join("inbox");
        let items: Vec<Item> = boards
            .iter()
            .map(|b| Item {
                key: format!("{key:016x}"),
                board: b.clone(),
                source: source.to_string(),
            })
            .collect();
        if items.is_empty() {
            return;
        }
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        let name = format!("{:013}-{}-{n}.json", now_ms(), std::process::id());
        if let Ok(text) = serde_json::to_string(&items) {
            let _ = write_atomic(&dir.join(name), &text);
        }
    }

    /// Hand a finished example to the worker (as a small file any program
    /// may write; the worker puts it into the file that is sent).
    fn hand_in(&self, ex: &UserExample) {
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        let name = format!("{:013}-{}-{n}.ex", now_ms(), std::process::id());
        if let Ok(text) = serde_json::to_string(ex) {
            let _ = write_atomic(&self.dir.join("inbox").join(name), &text);
        }
    }

    /// The user wants the solver: end a shared solve now and wait until it
    /// has let go of the card (it checks every round, so this is quick).
    pub(crate) fn stand_down(&self) {
        *lock_unpoisoned(&self.last_busy) = Instant::now();
        self.stop.store(true, Ordering::SeqCst);
        if !self.on_solver.load(Ordering::SeqCst) {
            return;
        }
        let t0 = Instant::now();
        while self.on_solver.load(Ordering::SeqCst) && t0.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(5));
        }
        *lock_unpoisoned(&self.last_busy) = Instant::now();
    }

    fn stats(&self) -> Stats {
        read_json(&self.dir.join("stats.json")).unwrap_or_default()
    }

    fn bump_stats(&self, f: impl FnOnce(&mut Stats)) {
        let mut s = self.stats();
        f(&mut s);
        if let Ok(text) = serde_json::to_string(&s) {
            let _ = write_atomic(&self.dir.join("stats.json"), &text);
        }
    }

    /// Solved examples that wait to be sent: the open file's lines and the
    /// sealed files' examples.
    fn ready(&self) -> usize {
        let outbox = self.dir.join("outbox");
        let open = std::fs::read_to_string(outbox.join("current.jsonl"))
            .map_or(0, |t| t.lines().filter(|l| !l.trim().is_empty()).count());
        let sealed: usize = files_of(&outbox, "jsonl")
            .iter()
            .filter(|p| p.file_name().and_then(|n| n.to_str()) != Some("current.jsonl"))
            .map(|p| std::fs::read_to_string(p).map_or(0, |t| t.lines().count().saturating_sub(2)))
            .sum();
        open + sealed
    }

    pub(crate) fn status(&self) -> ShareStatus {
        let s = self.settings();
        let stats = self.stats();
        let live = lock_unpoisoned(&self.live);
        let waiting = if live.elsewhere || !s.on {
            // the other program's list, or nobody's worker: read it off the disk
            read_json::<Vec<Item>>(&self.dir.join("queue.json")).map_or(0, |q| q.len())
        } else {
            live.waiting
        };
        ShareStatus {
            on: s.on,
            sender: if s.key.is_empty() {
                String::new()
            } else {
                s.sender()
            },
            name: s.name,
            postflop: s.postflop,
            reports: s.reports,
            hands: s.hands,
            pool: s.pool,
            waiting,
            ready: self.ready(),
            sent_examples: stats.sent_examples,
            sent_files: stats.sent_files,
            last_sent: stats.last_sent,
            too_big: stats.too_big,
            solving: live.solving.clone(),
            error: live.error.clone(),
            elsewhere: live.elsewhere,
        }
    }
}

// ---------------------------------------------------------------- hooks --

/// The Lab handed a flop to the postflop side: keep its situation when the
/// switch is on and the game is a plain GTOpen solve. Never fails the export.
pub(crate) fn note_export(
    share: &ShareState,
    lab: &solver::preflop::PreflopSolver,
    path: &[usize],
) {
    if !share.settings().on {
        return;
    }
    if let Ok(s) = lab.share_situation(path) {
        share.keep(s);
    }
}

/// The flop as every file writes it ("AsKd7c"), however it was typed.
fn plain_board(board: &str) -> Option<String> {
    let cards = solver::cards::parse_cards(board).ok()?;
    (cards.len() == 3).then(|| solver::cards::cards_to_string(&cards).replace(' ', ""))
}

/// A finished solve, as a hook hands it over.
pub(crate) struct Finished<'a> {
    /// The solver as the solve left it, made symmetric.
    pub solver: &'a Solver,
    /// Its root view, when the caller has read it anyway.
    pub view: Option<&'a solver::NodeView>,
    pub iterations: u32,
    /// Exploitability, % of the pot.
    pub exploit_pct: f64,
    pub seconds: f64,
    /// postflop, report or my-hands.
    pub source: &'a str,
    /// My Hands: the Lab export the hand's flop was built from.
    pub lab: Option<&'a LabRef>,
}

/// A solve finished: share it as it is (its own bet sizes, nothing solved
/// again) when the switch is on, it is a plain solve of a flop, and its
/// ranges are a kept Lab situation's as the Lab wrote them.
pub(crate) fn offer_solved(share: &ShareState, f: Finished) {
    let s = share.settings();
    let wanted = match f.source {
        "postflop" => s.postflop,
        "report" => s.reports,
        "my-hands" => s.hands,
        _ => false,
    };
    if !s.on || !wanted {
        return;
    }
    if let Some(ex) = own_example(share, &f) {
        share.hand_in(&ex);
    }
}

fn own_example(share: &ShareState, f: &Finished) -> Option<UserExample> {
    let solver = f.solver;
    let cfg = &solver.spot.config;
    let tree_cfg = &solver.spot.tree.config;
    let board = plain_board(&cfg.board)?;
    let accurate = f.exploit_pct.is_finite()
        && (0.0..=fmt::OWN_MAX_EXPLOIT).contains(&f.exploit_pct)
        && f.iterations > 0;
    if !accurate {
        return None;
    }
    // a plain solve only: a lock, a player model or the trust dial makes it
    // somebody's play, not the solve of the spot
    let locks = solver.locks_view();
    if !locks.locks.is_empty()
        || locks.profile != [0, 0]
        || solver.trust().is_some()
        || solver.has_fits()
    {
        return None;
    }
    let tree = fmt::OwnTree::of(tree_cfg)?;
    let classes = |text: &str| fmt::class_weights(&Range::parse(text).ok()?);
    let (oop, ip) = (classes(&cfg.range_oop)?, classes(&cfg.range_ip)?);
    let situation = match f.lab {
        // My Hands: the Lab's ranges, with the pot and stacks of the hand
        Some(lab) => share
            .find(&lab.range_oop, &lab.range_ip, lab.pot_bb, lab.stack_bb)
            .map(|(_, s)| s)
            .filter(|s| s.same_ranges(&oop, &ip))?,
        None => {
            share
                .find(
                    &cfg.range_oop,
                    &cfg.range_ip,
                    tree_cfg.starting_pot,
                    tree_cfg.effective_stack,
                )?
                .1
        }
    };
    let inputs = fmt::own_inputs(
        &board,
        [&oop, &ip],
        tree_cfg.starting_pot,
        tree_cfg.effective_stack,
        tree_cfg.rake_pct,
        tree_cfg.rake_cap,
        &situation.pot_type,
        &tree,
    )
    .ok()?;
    let values = match f.view {
        Some(view) => datagen::values_of(view, tree_cfg.starting_pot),
        None => datagen::extract_values(solver).ok()?,
    };
    let ex = UserExample {
        record: ExampleRecord {
            kind: "example".into(),
            inputs,
            values,
            iterations: f.iterations,
            exploit_pct_pot: (f.exploit_pct * 10_000.0).round() / 10_000.0,
            seconds: (f.seconds.max(0.0) * 100.0).round() / 100.0,
            tree_bytes: Some(solver.spot.vram_estimate_bytes()),
        },
        menu: Some(fmt::MENU_OWN.into()),
        tree: Some(tree),
        source: f.source.to_string(),
        seats: situation.seats.clone(),
        table: situation.table.clone(),
    };
    // an example that would not pass the validator's cheap checks is not kept
    (fmt::check_tags(&ex).is_none() && ex.check(fmt::USER_FORMAT_VERSION).is_none()).then_some(ex)
}

/// A postflop spot was solved on these flops: with the option to also solve
/// on the pool's bet sizes, put them on the worker's list when the spot is a
/// kept Lab situation as the Lab wrote it.
pub(crate) fn offer(share: &ShareState, spot: &SpotRequest, boards: &[String], source: &str) {
    let s = share.settings();
    let wanted = match source {
        "postflop" => s.postflop,
        "report" => s.reports,
        _ => false,
    };
    if !s.on || !s.pool || !wanted {
        return;
    }
    let boards: Vec<String> = boards.iter().filter_map(|b| plain_board(b)).collect();
    if boards.is_empty() {
        return;
    }
    if let Some((key, _)) = share.find(
        &spot.range_oop,
        &spot.range_ip,
        spot.starting_pot,
        spot.effective_stack,
    ) {
        share.enqueue(key, &boards, source);
    }
}

/// What My Hands says of the Lab export a hand's flop was built from: the
/// export's own two range texts, pot and stack, untouched.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct LabRef {
    range_oop: String,
    range_ip: String,
    pot_bb: f64,
    stack_bb: f64,
}

/// My Hands checked a hand whose flop came from this Lab export: with the
/// option to also solve on the pool's bet sizes, put the export's situation
/// on the worker's list, on a new random flop. The hand's own board, pot,
/// stacks and cards are not looked at.
pub(crate) fn offer_hand(share: &ShareState, lab: &LabRef) {
    let s = share.settings();
    if !s.on || !s.pool || !s.hands {
        return;
    }
    if let Some((key, _)) = share.find(&lab.range_oop, &lab.range_ip, lab.pot_bb, lab.stack_bb) {
        let n = share.seq.fetch_add(1, Ordering::Relaxed);
        let mut rng =
            datagen::Rng::new(now_ms() ^ key.rotate_left(17) ^ n.wrapping_mul(0x9E37_79B9));
        share.enqueue(key, &[datagen::random_flop(&mut rng)], "my-hands");
    }
}

// --------------------------------------------------------------- worker --

/// Something the user started wants the solver: end what is solved in the
/// background, a shared flop or a practice round's next one, and what prepares
/// the card, and wait until it has let go.
pub(crate) fn make_way(app: &AppState) {
    #[cfg(feature = "gpu")]
    crate::card_ready::end();
    app.share.stand_down();
    app.flops.stand_down();
}

/// True while anything the user started wants the solver.
pub(crate) fn busy(app: &AppState) -> bool {
    asked_for(app) || app.flops.running()
}

/// `busy` without a practice round's next flop, which makes way for all these.
pub(crate) fn asked_for(app: &AppState) -> bool {
    if lock_unpoisoned(&app.status).busy() || lock_unpoisoned(&app.report).running {
        return true;
    }
    let lab = lock_unpoisoned(&app.preflop)
        .as_ref()
        .map(|s| s.status.clone());
    if lab.is_some_and(|st| lock_unpoisoned(&st).state == "running") {
        return true;
    }
    hands::checking(app)
        || app.why.running()
        || crate::why_three::running()
        || app.resize.wanted()
        || multiway_api::running()
        || crate::multiway4_api::running()
}

/// `busy`, or Browse compares bet sizes by itself: that makes way for all
/// `busy` names, and the worker makes way for it.
fn in_use(app: &AppState) -> bool {
    busy(app) || app.resize.running()
}

enum Solved {
    Done(Box<ExampleRecord>),
    /// The user wanted the solver: the flop stays on the list.
    Stopped,
    /// The tree does not fit this PC: the flop is dropped.
    TooBig,
    Failed(String),
}

/// Solve one pool example as `solve-cli datagen` does (the pool's menu,
/// accuracy and round limit), ending at once when `stop` says so.
fn pool_solve(inputs: &datagen::ExampleInputs, stop: &dyn Fn() -> bool) -> Solved {
    let t0 = Instant::now();
    let spot = match Spot::new(inputs.spot_config()) {
        Ok(s) => s,
        Err(e) => return Solved::Failed(e),
    };
    let pot = spot.tree.config.starting_pot;
    let tree_bytes = spot.vram_estimate_bytes();
    let done = |solver: &mut Solver, iterations: u32, pct: f64| {
        solver.ensure_symmetric();
        match datagen::extract_values(solver) {
            Ok(values) => Solved::Done(Box::new(ExampleRecord {
                kind: "example".into(),
                inputs: inputs.clone(),
                values,
                iterations,
                exploit_pct_pot: (pct * 10_000.0).round() / 10_000.0,
                seconds: (t0.elapsed().as_secs_f64() * 100.0).round() / 100.0,
                tree_bytes: Some(tree_bytes),
            })),
            Err(e) => Solved::Failed(e),
        }
    };
    #[cfg(feature = "card")]
    if gpu_enabled() && solver::device::refused().is_none() && solver::gpu::vram_info_mb().is_some()
    {
        // Other GTOpen programs on this card (a pool generator, a validator)
        // take turns, and so does this solve. The wait can be long, so look
        // again afterwards whether the user wants the solver.
        let _turn = solver::gpu_turn::take();
        if stop() {
            return Solved::Stopped;
        }
        let mut solver = Solver::with_storage(Arc::new(spot), Storage::F32);
        let mut gpu = match solver::gpu::GpuSolver::new(&solver) {
            Ok(g) => g,
            // no fall-back to the CPU: a tree the card cannot hold would take minutes there
            Err(_) => return Solved::TooBig,
        };
        loop {
            if stop() {
                return Solved::Stopped;
            }
            if let Err(e) = gpu.iterate() {
                return Solved::Failed(e);
            }
            if gpu.iteration % 20 == 0 || gpu.iteration >= fmt::MAX_ITERATIONS {
                let pct = match gpu.exploitability(&solver) {
                    Ok(e) => e / pot * 100.0,
                    Err(e) => return Solved::Failed(e),
                };
                if pct <= fmt::TARGET_PCT || gpu.iteration >= fmt::MAX_ITERATIONS {
                    if let Err(e) = gpu.sync_to_cpu(&mut solver) {
                        return Solved::Failed(e);
                    }
                    let iterations = gpu.iteration;
                    drop(gpu);
                    return done(&mut solver, iterations, pct);
                }
            }
        }
    }
    if spot.arena_bytes_for(Storage::Compressed) as f64 / 1e6 > CPU_MAX_MB {
        return Solved::TooBig;
    }
    let mut solver = Solver::with_storage(Arc::new(spot), Storage::Compressed);
    loop {
        if stop() {
            return Solved::Stopped;
        }
        solver.iterate();
        if solver.iteration.is_multiple_of(20) || solver.iteration >= fmt::MAX_ITERATIONS {
            let pct = solver.exploitability() / pot * 100.0;
            if pct <= fmt::TARGET_PCT || solver.iteration >= fmt::MAX_ITERATIONS {
                let iterations = solver.iteration;
                return done(&mut solver, iterations, pct);
            }
        }
    }
}

fn engine() -> &'static str {
    #[cfg(feature = "card")]
    if gpu_enabled() && solver::device::refused().is_none() && solver::gpu::vram_info_mb().is_some()
    {
        return "gpu";
    }
    "cpu"
}

/// What the worker holds between its looks at the list.
struct Worker {
    queue: Vec<Item>,
    seen: HashSet<String>,
    retry_at: Instant,
    retry: Duration,
    lock_at: Instant,
    /// When the open file got its first example.
    open_since: Option<Instant>,
}

fn seen_key(job: u64, index: u32) -> String {
    format!("{job} {index}")
}

impl ShareState {
    /// Take or keep the worker's lock; false while another program holds it.
    fn hold_lock(&self, w: &mut Worker) -> bool {
        let path = self.dir.join("worker.lock");
        let me = std::process::id();
        let held: Option<(u32, u64)> = read_json::<serde_json::Value>(&path)
            .and_then(|v| Some((v["pid"].as_u64()? as u32, v["at"].as_u64()?)));
        if let Some((pid, at)) = held {
            if pid != me && now_ms().saturating_sub(at) < LOCK_FRESH_MS {
                return false;
            }
            if pid == me && w.lock_at.elapsed() < LOCK_EVERY {
                return true;
            }
        }
        w.lock_at = Instant::now();
        write_atomic(
            &path,
            &serde_json::json!({"pid": me, "at": now_ms()}).to_string(),
        )
        .is_ok()
    }

    fn save_queue(&self, w: &Worker) {
        if let Ok(text) = serde_json::to_string(&w.queue) {
            let _ = write_atomic(&self.dir.join("queue.json"), &text);
        }
        lock_unpoisoned(&self.live).waiting = w.queue.len();
    }

    fn mark_seen(&self, w: &mut Worker, key: &str) {
        if w.seen.insert(key.to_string()) {
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.dir.join("seen.txt"))
            {
                let _ = writeln!(f, "{key}");
            }
        }
    }

    /// Take the finished solves of the inbox into the file that is sent:
    /// each solve once, ever (the same spot solved again is not sent twice).
    fn take_solved(&self, w: &mut Worker) {
        for path in files_of(&self.dir.join("inbox"), "ex") {
            let ex: Option<UserExample> = read_json(&path);
            let _ = std::fs::remove_file(&path);
            let Some(ex) = ex else { continue };
            let key = seen_key(ex.record.inputs.job, ex.record.inputs.index);
            // a relay that stays away must not fill the disk
            let full = files_of(&self.dir.join("outbox"), "jsonl").len() > MAX_OUTBOX_FILES;
            if w.seen.contains(&key) || full {
                continue;
            }
            match self.store(w, &ex) {
                Ok(()) => self.mark_seen(w, &key),
                Err(e) => {
                    lock_unpoisoned(&self.live).error = format!("could not keep a solve: {e}")
                }
            }
        }
    }

    /// The option to also solve on the pool's bet sizes is off: nothing
    /// waits for the solver. What was waiting is forgotten, so it can be
    /// listed again if the option is ever ticked.
    fn drop_queue(&self, w: &mut Worker) {
        for item in std::mem::take(&mut w.queue) {
            let inputs = u64::from_str_radix(&item.key, 16)
                .ok()
                .and_then(|k| self.situation(k))
                .and_then(|s| s.inputs(&item.board).ok());
            if let Some(inputs) = inputs {
                w.seen.remove(&seen_key(inputs.job, inputs.index));
            }
        }
        let mut text: Vec<&str> = w.seen.iter().map(String::as_str).collect();
        text.sort_unstable();
        let _ = write_atomic(&self.dir.join("seen.txt"), &(text.join("\n") + "\n"));
        self.save_queue(w);
    }

    /// Take the inbox files into the list: each flop of a situation once,
    /// ever (a flop solved before is not solved again).
    fn take_inbox(&self, w: &mut Worker) {
        let files = files_of(&self.dir.join("inbox"), "json");
        if files.is_empty() {
            return;
        }
        for path in files {
            let items: Vec<Item> = read_json(&path).unwrap_or_default();
            let _ = std::fs::remove_file(&path);
            for item in items {
                let Some(inputs) = u64::from_str_radix(&item.key, 16)
                    .ok()
                    .and_then(|k| self.situation(k))
                    .and_then(|s| s.inputs(&item.board).ok())
                else {
                    continue;
                };
                let key = seen_key(inputs.job, inputs.index);
                if w.seen.contains(&key) || w.queue.len() >= MAX_QUEUE {
                    continue;
                }
                self.mark_seen(w, &key);
                w.queue.push(item);
            }
        }
        self.save_queue(w);
    }

    /// Add a solved example to the open file.
    fn store(&self, w: &mut Worker, ex: &UserExample) -> Result<(), String> {
        let dir = self.dir.join("outbox");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let line = serde_json::to_string(ex).map_err(|e| e.to_string())?;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("current.jsonl"))
            .map_err(|e| e.to_string())?;
        writeln!(f, "{line}").map_err(|e| e.to_string())?;
        w.open_since.get_or_insert_with(Instant::now);
        Ok(())
    }

    /// Close the open file into one that can be sent: when it is full, or
    /// when nothing more is waiting to be solved (`all`) and it holds a
    /// batch or has waited long enough.
    fn seal(&self, w: &mut Worker, settings: &Settings, all: bool) {
        let open = self.dir.join("outbox").join("current.jsonl");
        let Ok(text) = std::fs::read_to_string(&open) else {
            return;
        };
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        if lines.is_empty() {
            return;
        }
        let waited = w.open_since.get_or_insert_with(Instant::now).elapsed();
        // While flops are still waiting the file grows to its full size, so
        // a long list (a whole My Hands session) goes out as a few big
        // files and not as hundreds of small ones.
        let full = lines.len() >= fmt::MAX_EXAMPLES;
        let enough = all && (lines.len() >= BATCH || waited >= BATCH_WAIT);
        if !(full || enough || waited >= BATCH_WAIT * 6) {
            return;
        }
        let take = lines.len().min(fmt::MAX_EXAMPLES);
        let ms = now_ms();
        let secs = ms / 1000;
        let mut tag = (ms % 0x10000) as u16;
        let outbox = self.dir.join("outbox");
        let Some(batch) = (0..=u16::MAX).find_map(|_| {
            let candidate = format!("b{secs}-{tag:04x}");
            tag = tag.wrapping_add(1);
            (!outbox.join(format!("{candidate}.jsonl")).exists()).then_some(candidate)
        }) else {
            return;
        };
        let header = UserHeader::new(&settings.sender(), &batch, take as u32, engine());
        let mut out = serde_json::to_string(&header).unwrap_or_default();
        for l in &lines[..take] {
            out.push('\n');
            out.push_str(&named_menu(l));
        }
        out.push_str(&format!("\n{{\"type\":\"done\",\"examples\":{take}}}\n"));
        if write_atomic(&outbox.join(format!("{batch}.jsonl")), &out).is_err() {
            return;
        }
        // what did not fit stays open
        let rest: String = lines[take..].iter().map(|l| format!("{l}\n")).collect();
        if rest.is_empty() {
            let _ = std::fs::remove_file(&open);
            w.open_since = None;
        } else {
            let _ = write_atomic(&open, &rest);
        }
    }

    /// Send the sealed files, oldest first. A failure keeps the file and is
    /// tried again later, at longer and longer pauses.
    fn send(&self, w: &mut Worker, settings: &Settings) {
        if Instant::now() < w.retry_at {
            return;
        }
        let outbox = self.dir.join("outbox");
        for path in files_of(&outbox, "jsonl") {
            let Some(batch) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| *s != "current")
                .map(str::to_string)
            else {
                continue;
            };
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let examples = text.lines().count().saturating_sub(2) as u64;
            if let Some(text) = under_name(&text, &settings.sender()) {
                if write_atomic(&path, &text).is_err() {
                    return; // a full disk: it is tried again
                }
            }
            let Some(relay) = self.relay_now() else {
                lock_unpoisoned(&self.live).error =
                    "sharing is paused for now; your solves are kept and sent later".to_string();
                w.retry_at = Instant::now() + ADDRESS_AGAIN;
                return;
            };
            // The published relay is asked once whether it reads this
            // build's files: one that was not updated yet would refuse them
            // for good, so they wait instead.
            if self.address_file.is_some() && !lock_unpoisoned(&self.reads).contains(&relay) {
                let health = read_small(&format!("{relay}/health"), 60);
                if !health.is_ok_and(|text| relay_reads(&text)) {
                    lock_unpoisoned(&self.live).error =
                        "the relay is not ready yet; your solves are kept and sent later"
                            .to_string();
                    w.retry_at = Instant::now() + ADDRESS_AGAIN;
                    return;
                }
                lock_unpoisoned(&self.reads).insert(relay.clone());
            }
            match post_file(&relay, &path, &batch, settings) {
                Ok(()) => {
                    let sent = self.dir.join("sent");
                    let _ = std::fs::create_dir_all(&sent);
                    let _ = std::fs::rename(&path, sent.join(format!("{batch}.jsonl")));
                    let old = files_of(&sent, "jsonl");
                    for p in old.iter().take(old.len().saturating_sub(MAX_SENT_FILES)) {
                        let _ = std::fs::remove_file(p);
                    }
                    self.bump_stats(|s| {
                        s.sent_examples += examples;
                        s.sent_files += 1;
                        s.last_sent = now_ms() / 1000;
                    });
                    lock_unpoisoned(&self.live).error.clear();
                    w.retry = RETRY;
                }
                Err(Refused::ForGood(why)) => {
                    // the relay read the file and will never take it: sending it again cannot help
                    let bad = self.dir.join("refused");
                    let _ = std::fs::create_dir_all(&bad);
                    let _ = std::fs::rename(&path, bad.join(format!("{batch}.jsonl")));
                    lock_unpoisoned(&self.live).error = why;
                }
                Err(Refused::Later(why)) => {
                    lock_unpoisoned(&self.live).error = why;
                    w.retry_at = Instant::now() + w.retry;
                    w.retry = (w.retry * 2).min(RETRY_MAX);
                    return;
                }
            }
        }
    }
}

/// A line of the open file with its menu named: an example kept by a build
/// from before own solves (1.35) names none and is of the pool's menu.
fn named_menu(line: &str) -> std::borrow::Cow<'_, str> {
    if line.contains("\"menu\":") {
        return line.into();
    }
    match serde_json::from_str::<serde_json::Value>(line) {
        Ok(mut v) if v.is_object() => {
            v["menu"] = datagen::MENU.into();
            v.to_string().into()
        }
        _ => line.into(),
    }
}

/// True when a relay's answer at `/health` says it reads the files this
/// build writes (`"formats": [1, 2]`). A relay from before own solves says
/// nothing of formats and would refuse such a file for good.
pub(crate) fn relay_reads(health: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(health.trim()).is_ok_and(|v| {
        v["formats"].as_array().is_some_and(|a| {
            a.iter()
                .any(|x| x.as_u64() == Some(fmt::USER_FORMAT_VERSION as u64))
        })
    })
}

enum Refused {
    /// Not now (no network, the relay is asleep or busy): try again later.
    Later(String),
    /// The relay will not take this file.
    ForGood(String),
}

/// The relay's address out of the published file: `{"relay": "https://host"}`.
/// `Ok(None)` when the file says `"relay": ""` (sharing is paused). Only a
/// plain https address of a host is taken, so a damaged file cannot send
/// anything anywhere odd.
pub(crate) fn relay_address(text: &str) -> Result<Option<String>, String> {
    let v: serde_json::Value =
        serde_json::from_str(text.trim()).map_err(|e| format!("not JSON ({e})"))?;
    let relay = v["relay"]
        .as_str()
        .ok_or("no \"relay\" in the address file")?
        .trim()
        .trim_end_matches('/');
    if relay.is_empty() {
        return Ok(None);
    }
    let host = relay
        .strip_prefix("https://")
        .ok_or("the relay's address must start with https://")?;
    let plain = !host.is_empty()
        && host.len() <= 120
        && host.contains('.')
        && !host.starts_with(['.', '-'])
        && !host.ends_with(['.', '-'])
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    if !plain {
        return Err("the relay's address is not a plain host name".to_string());
    }
    Ok(Some(relay.to_string()))
}

/// A small text from a web address (with the system's `curl`, given this
/// many seconds) or, in tests, a local file.
fn read_small(source: &str, seconds: u32) -> Result<String, String> {
    const MAX: usize = 4096;
    let data = if source.starts_with("https://") || source.starts_with("http://") {
        let out = std::process::Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--connect-timeout",
                "15",
                "--max-time",
                &seconds.to_string(),
                "--max-filesize",
                &MAX.to_string(),
                source,
            ])
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("curl could not be started ({e})"))?;
        if !out.status.success() {
            return Err("the address file could not be read".to_string());
        }
        out.stdout
    } else {
        std::fs::read(source).map_err(|e| e.to_string())?
    };
    if data.len() > MAX {
        return Err("the address file is too large".to_string());
    }
    String::from_utf8(data).map_err(|_| "the address file is not text".to_string())
}

/// A sealed file's text with `sender` in its first line, or `None` when it
/// names that sender already. The name can change while a file waits: the relay
/// refuses a file for good that names another sender than the one it comes
/// from, and a name the user took back must not be published after that.
fn under_name(text: &str, sender: &str) -> Option<String> {
    let (first, rest) = text.split_once('\n')?;
    let mut header: UserHeader = serde_json::from_str(first).ok()?;
    if header.contributor == sender {
        return None;
    }
    header.contributor = sender.into();
    Some(format!("{}\n{rest}", serde_json::to_string(&header).ok()?))
}

/// POST one sealed file to the relay with the system's `curl` (Windows 10
/// and later ship it). The relay answers JSON; a file is taken only when it
/// says `"ok": true` with a 2xx.
fn post_file(relay: &str, path: &Path, batch: &str, settings: &Settings) -> Result<(), Refused> {
    let name = if settings.name.is_empty() {
        "anon"
    } else {
        &settings.name
    };
    let out = std::process::Command::new("curl")
        .args([
            "--silent",
            "--show-error",
            "--location",
            "--connect-timeout",
            "20",
            "--max-time",
            "240",
            "--request",
            "POST",
            "--header",
            "Content-Type: application/x-ndjson",
            "--header",
            &format!("X-GTOpen-Name: {name}"),
            "--header",
            &format!("X-GTOpen-Key: {}", settings.key),
            "--header",
            &format!("X-GTOpen-Batch: {batch}"),
            "--write-out",
            "\n%{http_code}",
            "--data-binary",
        ])
        .arg(format!("@{}", path.display()))
        .arg(format!("{relay}/upload"))
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| Refused::Later(format!("curl could not be started ({e})")))?;
    let text = String::from_utf8_lossy(&out.stdout);
    let (body, code) = text.rsplit_once('\n').unwrap_or(("", text.as_ref()));
    let code: u32 = code.trim().parse().unwrap_or(0);
    let said = || {
        serde_json::from_str::<serde_json::Value>(body.trim())
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_string))
            .unwrap_or_else(|| format!("the relay answered {code}"))
    };
    let taken =
        serde_json::from_str::<serde_json::Value>(body.trim()).is_ok_and(|v| v["ok"] == true);
    match code {
        200..=299 if taken => Ok(()),
        // a page of somebody else (a host that says the relay is asleep or
        // being built): the file was not taken
        200..=299 => Err(Refused::Later("the relay is not answering yet".to_string())),
        // the file itself is wrong (400, 413, 422): keep it out of the way
        400 | 413 | 422 => Err(Refused::ForGood(said())),
        0 => {
            let why = String::from_utf8_lossy(&out.stderr);
            Err(Refused::Later(
                why.lines()
                    .last()
                    .unwrap_or("the relay could not be reached")
                    .trim()
                    .to_string(),
            ))
        }
        _ => Err(Refused::Later(said())),
    }
}

/// One look at the list: returns true when a flop was worked on (the caller
/// then looks again at once instead of waiting a tick).
fn tick(app: &AppState, w: &mut Worker) -> bool {
    let share = &app.share;
    let settings = share.settings();
    if !settings.on || settings.key.is_empty() {
        let mut live = lock_unpoisoned(&share.live);
        live.solving.clear();
        live.elsewhere = false;
        return false;
    }
    if !share.hold_lock(w) {
        lock_unpoisoned(&share.live).elsewhere = true;
        return false;
    }
    lock_unpoisoned(&share.live).elsewhere = false;
    share.take_solved(w);
    share.take_inbox(w);
    if !settings.pool && !w.queue.is_empty() {
        share.drop_queue(w);
    }
    // while a hands check or a report runs more solves are on their way: the
    // file fills up, so a long check goes out as a few big files
    let more = hands::checking(app) || lock_unpoisoned(&app.report).running;
    share.seal(w, &settings, w.queue.is_empty() && !more);
    share.send(w, &settings);
    if w.queue.is_empty() {
        return false;
    }
    if in_use(app) {
        *lock_unpoisoned(&share.last_busy) = Instant::now();
        return false;
    }
    if lock_unpoisoned(&share.last_busy).elapsed() < QUIET {
        return false;
    }
    let item = w.queue[0].clone();
    let found = u64::from_str_radix(&item.key, 16)
        .ok()
        .and_then(|k| share.situation(k))
        .and_then(|s| Some((s.inputs(&item.board).ok()?, s)));
    let Some((inputs, situation)) = found else {
        // its situation is gone (pruned): nothing to solve
        w.queue.remove(0);
        share.save_queue(w);
        return true;
    };
    share.stop.store(false, Ordering::SeqCst);
    share.on_solver.store(true, Ordering::SeqCst);
    lock_unpoisoned(&share.live).solving = item.board.clone();
    // the user may have started something or turned sharing off between the look above and here
    let now = share.settings();
    let result = if share.stop.load(Ordering::SeqCst) || in_use(app) || !now.on || !now.pool {
        Solved::Stopped
    } else {
        // ends on a stand-down at once, and within a second of anything
        // else that takes the solver (looked at every 25 rounds)
        let rounds = std::cell::Cell::new(0u32);
        let stop = || {
            rounds.set(rounds.get() + 1);
            share.stop.load(Ordering::SeqCst)
                || (rounds.get().is_multiple_of(25) && {
                    let now = share.settings();
                    in_use(app) || !now.on || !now.pool
                })
        };
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| pool_solve(&inputs, &stop)))
            .unwrap_or_else(|p| Solved::Failed(panic_msg(p.as_ref()).to_string()))
    };
    share.on_solver.store(false, Ordering::SeqCst);
    lock_unpoisoned(&share.live).solving.clear();
    match result {
        Solved::Stopped => {
            *lock_unpoisoned(&share.last_busy) = Instant::now();
            return false;
        }
        Solved::Done(record) => {
            let ex = UserExample {
                record: *record,
                menu: Some(datagen::MENU.into()),
                tree: None,
                source: item.source.clone(),
                seats: situation.seats.clone(),
                table: situation.table.clone(),
            };
            // an example that would not pass the validator's cheap checks is not kept
            if fmt::check_tags(&ex).is_none() {
                if let Err(e) = share.store(w, &ex) {
                    lock_unpoisoned(&share.live).error = format!("could not keep a solve: {e}");
                    return false;
                }
            }
        }
        Solved::TooBig => share.bump_stats(|s| s.too_big += 1),
        Solved::Failed(e) => eprintln!("share: {} could not be solved: {e}", item.board),
    }
    w.queue.remove(0);
    share.save_queue(w);
    true
}

/// Start the worker thread. It idles (one small file read every two
/// seconds) while the switch is off.
pub(crate) fn start(app: Arc<AppState>) {
    std::thread::spawn(move || {
        let share = &app.share;
        let mut w = Worker {
            queue: read_json(&share.dir.join("queue.json")).unwrap_or_default(),
            seen: std::fs::read_to_string(share.dir.join("seen.txt"))
                .map(|t| t.lines().map(str::to_string).collect())
                .unwrap_or_default(),
            retry_at: Instant::now(),
            retry: RETRY,
            lock_at: Instant::now() - LOCK_EVERY,
            open_since: None,
        };
        lock_unpoisoned(&share.live).waiting = w.queue.len();
        loop {
            if !tick(&app, &mut w) {
                std::thread::sleep(TICK);
            }
        }
    });
}

// ------------------------------------------------------------ endpoints --

pub(crate) async fn get(State(state): State<Arc<AppState>>) -> Json<ShareStatus> {
    Json(state.share.status())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SetRequest {
    on: Option<bool>,
    name: Option<String>,
    postflop: Option<bool>,
    reports: Option<bool>,
    hands: Option<bool>,
    pool: Option<bool>,
}

pub(crate) async fn set(
    State(state): State<Arc<AppState>>,
    Json(req): Json<SetRequest>,
) -> Result<Json<ShareStatus>, ApiError> {
    let share = &state.share;
    let mut s = share.settings();
    if let Some(name) = &req.name {
        s.name = clean_name(name).map_err(bad_request)?;
    }
    s.on = req.on.unwrap_or(s.on);
    s.postflop = req.postflop.unwrap_or(s.postflop);
    s.reports = req.reports.unwrap_or(s.reports);
    s.hands = req.hands.unwrap_or(s.hands);
    s.pool = req.pool.unwrap_or(s.pool);
    if s.on && s.key.is_empty() {
        s.key = new_key();
    }
    share.save_settings(&s).map_err(bad_request)?;
    if !s.on || !s.pool {
        // switched off: a shared solve on the card ends now
        let app = state.clone();
        let _ = tokio::task::spawn_blocking(move || app.share.stand_down()).await;
    }
    Ok(Json(share.status()))
}

/// The files sent last, newest first, for the panel's "see what was sent".
pub(crate) async fn sent(State(state): State<Arc<AppState>>) -> Json<serde_json::Value> {
    let dir = state.share.dir.join("sent");
    let files: Vec<serde_json::Value> = files_of(&dir, "jsonl")
        .iter()
        .rev()
        .filter_map(|p| {
            let name = p.file_stem()?.to_str()?.to_string();
            let examples =
                std::fs::read_to_string(p).map_or(0, |t| t.lines().count().saturating_sub(2));
            Some(serde_json::json!({"name": name, "examples": examples}))
        })
        .collect();
    Json(serde_json::json!({
        "folder": std::fs::canonicalize(&dir).unwrap_or(dir).display().to_string(),
        "files": files,
    }))
}

#[derive(Deserialize)]
pub(crate) struct SentQuery {
    name: String,
}

/// One sent file as text, exactly as it left the PC.
pub(crate) async fn sent_file(
    State(state): State<Arc<AppState>>,
    Query(q): Query<SentQuery>,
) -> Result<String, ApiError> {
    if !datagen::plain_name(&q.name) || is_windows_reserved(&q.name) {
        return Err(bad_request("not a file name"));
    }
    std::fs::read_to_string(
        state
            .share
            .dir
            .join("sent")
            .join(format!("{}.jsonl", q.name)),
    )
    .map_err(|_| (StatusCode::NOT_FOUND, "no such file".into()))
}

#[cfg(test)]
#[path = "share_tests.rs"]
mod tests;
