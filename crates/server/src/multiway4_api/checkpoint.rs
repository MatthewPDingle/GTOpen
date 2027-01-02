//! GTO4PF01 interoperability. The solver owns the checkpoint and validates
//! every arena. Only the bounded JSON prefix is buffered here. An optional
//! field inside its extensible config holds the page's labels and last check.
//! An unmodified Mw4Solver can still read the file, and vice versa.

use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Seek, Write},
    path::PathBuf,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Instant,
};

use axum::{extract::State, Extension, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use solver::{
    cards::card_to_string,
    multiway4::{tree::Kind, Mw4Progress, Mw4Solver, Mw4Spot, NP},
    without_locks::SavedPlay,
    Algorithm, PathStep, Storage,
};

use super::{
    arena_bytes, build_spot, install,
    locks::{Label, LockBook},
    with_game, Game, Layout, Limits, SpotRequest, TreeInfo, SMALLER,
};
use crate::{bad_request, lock_unpoisoned, replace_postflop, ApiError, AppState, SaveRequest};

const MAGIC: &[u8; 8] = b"GTO4PF01";
const MAX_HEADER: usize = 16 << 20;

#[derive(Default, Serialize, Deserialize)]
struct Page {
    seats: Option<[String; NP]>,
    locks_moved: bool,
    labels: Vec<Label>,
    measured: Option<Measurement>,
}

#[derive(Serialize, Deserialize)]
struct Measurement {
    gaps: [f64; NP],
    evs: [f64; NP],
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    config: Value,
    entries: u64,
    blocks: u32,
    iteration: u32,
    storage: Storage,
    algo: Algorithm,
    iso: bool,
    prediction: bool,
    locks: BTreeMap<u32, Vec<f32>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    without_locks: Option<SavedPlay>,
}

fn header_len(prefix: &[u8]) -> io::Result<usize> {
    let len = u32::from_le_bytes(prefix[8..12].try_into().unwrap()) as usize;
    if &prefix[..8] != MAGIC || len > MAX_HEADER {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid four-player checkpoint header",
        ));
    }
    Ok(len)
}

struct Writer<'a> {
    file: &'a mut File,
    prefix: Vec<u8>,
    page: Option<Page>,
}

impl Write for Writer<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.page.is_none() {
            return self.file.write(bytes);
        }
        self.prefix.extend_from_slice(bytes);
        if self.prefix.len() >= 12 {
            let end = 12 + header_len(&self.prefix)?;
            if self.prefix.len() >= end {
                let mut h: Header = serde_json::from_slice(&self.prefix[12..end])?;
                h.config["postflop_ui"] = serde_json::to_value(self.page.take())?;
                let data = serde_json::to_vec(&h)?;
                if data.len() > MAX_HEADER {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "four-player checkpoint header too large",
                    ));
                }
                self.file.write_all(MAGIC)?;
                self.file.write_all(&(data.len() as u32).to_le_bytes())?;
                self.file.write_all(&data)?;
                self.file.write_all(&self.prefix[end..])?;
                self.prefix = Vec::new();
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub(crate) fn save_path(name: &str) -> Result<PathBuf, ApiError> {
    let clean: String = name
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_' || *c == ' ' || *c == '.')
        .collect();
    let clean = clean.trim();
    if clean.is_empty() || clean.trim_matches('.').trim().is_empty() {
        return Err(bad_request("invalid save name"));
    }
    crate::named_file(crate::saves_dir(), clean, "gto4").map_err(bad_request)
}

pub(super) async fn save(Json(req): Json<SaveRequest>) -> Result<Json<Value>, ApiError> {
    let path = save_path(&req.name)?;
    let writing = crate::saves::writing(&path);
    with_game(true, move |game, session| {
        let _writing = writing;
        let page = {
            let st = lock_unpoisoned(&session.status);
            Page {
                seats: st.spot_request.as_ref().and_then(|r| r.seats.clone()),
                locks_moved: st.locks_moved,
                labels: game.locks.labels(),
                measured: st
                    .measured_at(game.solver.iteration())
                    .then_some(Measurement {
                        gaps: st.gaps,
                        evs: st.evs,
                    }),
            }
        };
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = path.with_extension(format!("gto4.tmp{}-{seq}", std::process::id()));
        let mut file = File::create_new(&tmp).map_err(|e| e.to_string())?;
        let result = (|| {
            game.solver.save(Writer {
                file: &mut file,
                prefix: vec![],
                page: Some(page),
            })?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, &path)
        })();
        if let Err(e) = result {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        Ok(json!({"ok": true, "path": path}))
    })
    .await
}

// Decode the solver's exact IEEE tags for the arena-free sizing pass.
// The real loader reads and checks the original bytes on the same handle.
fn decode_numbers(v: &mut Value) {
    match v {
        Value::Object(m) if m.len() == 1 && m.contains_key("$f64") => {
            if let Some(bits) = m["$f64"].as_u64() {
                *v = f64::from_bits(bits).into();
            }
        }
        Value::Object(m) => m.values_mut().for_each(decode_numbers),
        Value::Array(a) => a.iter_mut().for_each(decode_numbers),
        _ => {}
    }
}

type SavedPoint = (Vec<PathStep>, Vec<f32>);

/// One block per ordered runout, decisions in preorder. This also recovers
/// the lines of locks in native checkpoints that have no page metadata.
fn lock_paths(
    spot: &Mw4Spot,
    layout: &Layout,
    locks: BTreeMap<u32, Vec<f32>>,
) -> Result<Vec<SavedPoint>, String> {
    let nodes = &spot.tree().nodes;
    let mut locks = locks.into_iter().peekable();
    let mut first = 0;
    let mut out = vec![];
    for (target, n) in nodes.iter().enumerate() {
        if locks.peek().is_none() {
            break;
        }
        if !matches!(n.kind, Kind::Action(_)) {
            continue;
        }
        let count = layout.runs[n.street as usize];
        while locks
            .peek()
            .is_some_and(|(id, _)| (*id as usize) < first + count)
        {
            let (id, sigma) = locks.next().unwrap();
            let mut ordinal = id as usize - first;
            let mut deck = layout.deck.clone();
            let mut path = vec![];
            let mut idx = 0;
            while idx < target {
                let cur = &nodes[idx];
                match cur.kind {
                    Kind::Action(_) => {
                        let index = cur
                            .actions
                            .partition_point(|&(_, child)| child <= target)
                            .checked_sub(1)
                            .ok_or("invalid lock path")?;
                        path.push(PathStep::Action { index });
                        idx = cur.actions[index].1;
                    }
                    Kind::Chance(child) => {
                        let stride = if n.street - cur.street == 2 {
                            deck.len() - 1
                        } else {
                            1
                        };
                        let card = deck.remove(ordinal / stride);
                        ordinal %= stride;
                        path.push(PathStep::Card {
                            card: card_to_string(card),
                        });
                        idx = child;
                    }
                    _ => return Err("invalid lock path".into()),
                }
            }
            out.push((path, sigma));
        }
        first += count;
    }
    if locks.next().is_some() {
        return Err("unknown lock block".into());
    }
    Ok(out)
}

struct Loaded {
    game: Game,
    tree: TreeInfo,
    request: SpotRequest,
    moved: bool,
    progress: Option<Mw4Progress>,
    in_file: bool,
}

fn read_save(mut file: File, limits: Limits) -> Result<Loaded, String> {
    let start = Instant::now();
    let mut prefix = [0; 12];
    file.read_exact(&mut prefix).map_err(|e| e.to_string())?;
    let len = header_len(&prefix).map_err(|e| e.to_string())?;
    let mut data = vec![0; len];
    file.read_exact(&mut data).map_err(|e| e.to_string())?;
    let mut header: Header = serde_json::from_slice(&data).map_err(|e| e.to_string())?;
    super::algorithm(header.algo.name())?;
    drop(data);
    let page: Page = match header
        .config
        .as_object_mut()
        .and_then(|m| m.remove("postflop_ui"))
    {
        Some(page) => serde_json::from_value(page).map_err(|e| e.to_string())?,
        None => Page::default(),
    };
    decode_numbers(&mut header.config);
    let cfg = serde_json::from_value(header.config).map_err(|e| e.to_string())?;
    let cap = limits.cap_mb();
    let probe = build_spot(cfg, limits)?;
    let layout = Layout::new(&probe)?;
    let bytes = arena_bytes(&probe, header.storage, header.prediction);
    let in_file = header.without_locks.is_some_and(SavedPlay::is_kept);
    let kept_bytes = if in_file { probe.play_bytes() } else { 0 };
    if header.entries != probe.tree().entries
        || header.blocks != probe.tree().blocks
        || file.metadata().map_err(|e| e.to_string())?.len() != 12 + len as u64 + bytes + kept_bytes
    {
        return Err("inconsistent or truncated four-player checkpoint".into());
    }
    // Both the game and its undo journal keep the locked rows.
    let lock_bytes = header
        .locks
        .values()
        .map(|s| s.len() as u64 * 8)
        .sum::<u64>();
    let overhead = layout.tree_bytes + lock_bytes;
    let available = ((cap * 1e6) as u64).saturating_sub(overhead);
    if bytes > available {
        return Err(format!("Four-player save needs {:.2} MB including the tree, over the RAM cap of {cap:.2} MB. {SMALLER}", (bytes + overhead) as f64 / 1e6));
    }
    drop(probe);

    // In particular, a bad value at the very end of a checkpoint must not
    // cost the player the current unsaved solve. No old-arena credit here.
    file.rewind().map_err(|e| e.to_string())?;
    let solver = Mw4Solver::load(file, limits.max_nodes, available).map_err(|e| e.to_string())?;
    let points = lock_paths(solver.spot(), &layout, header.locks)?;
    let locks = LockBook::from_save(&solver, page.labels, points)?;
    let tree = TreeInfo::new(
        &solver,
        layout.nodes,
        layout.tree_bytes,
        start.elapsed().as_secs_f64(),
    );
    let request = SpotRequest::from_spot(solver.spot(), solver.algo, page.seats)?;
    let progress = match page.measured {
        Some(m) => {
            if !m.evs.iter().all(|v| v.is_finite())
                || !m.gaps.iter().all(|v| v.is_finite() && *v >= 0.0)
            {
                return Err("corrupt measurement in checkpoint".into());
            }
            let exploit_chips = m.gaps.iter().sum::<f64>() / NP as f64;
            let exploit_pct_pot = 100.0 * exploit_chips / request.starting_pot;
            if !exploit_chips.is_finite() || !exploit_pct_pot.is_finite() {
                return Err("corrupt measurement in checkpoint".into());
            }
            Some(Mw4Progress {
                iteration: solver.iteration(),
                evs: m.evs,
                gaps: m.gaps,
                exploit_chips,
                exploit_pct_pot,
                elapsed_secs: 0.0,
            })
        }
        None => None,
    };
    Ok(Loaded {
        game: Game { solver, locks },
        tree,
        request,
        moved: page.locks_moved,
        progress,
        in_file,
    })
}

pub(super) async fn load(
    State(app): State<Arc<AppState>>,
    Extension(limits): Extension<Limits>,
    Json(req): Json<SaveRequest>,
) -> Result<Json<super::Status>, ApiError> {
    let path = save_path(&req.name)?;
    let reading = crate::saves::reading(&path);
    crate::still_there(&path, &req.name)?;
    let _preparing = super::PREPARING.lock().await;
    let loaded = tokio::task::spawn_blocking(move || {
        let _reading = reading;
        read_save(File::open(path).map_err(|e| e.to_string())?, limits)
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
    .map_err(bad_request)?;
    replace_postflop(app, move |_, old| {
        drop(old);
        Ok(install(
            loaded.game,
            loaded.tree,
            loaded.request,
            loaded.moved,
            loaded.progress,
            loaded.in_file,
        ))
    })
    .await
}
