//! The saves on the disk, solves and preflop games: the lists of them, and how
//! one is deleted.

use std::{
    cmp::Reverse,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

use axum::{extract::State, http::StatusCode, Json};
use serde::{Deserialize, Serialize, Serializer};
use serde_json::{json, Value};

use crate::{bad_request, lock_unpoisoned, multiway4_api, multiway_api, ApiError, AppState};

// ----- the lists -----

#[derive(Serialize)]
pub(crate) struct Save {
    pub(crate) name: String,
    bytes: u64,
    /// When it was written; in the reply as unix seconds.
    #[serde(serialize_with = "unix_seconds")]
    saved: SystemTime,
    /// Another one once the file is written again, also within a second.
    rev: String,
}

fn rev(file: &std::fs::Metadata) -> String {
    let at = file.modified().unwrap_or(SystemTime::UNIX_EPOCH);
    let since = at.duration_since(SystemTime::UNIX_EPOCH);
    format!("{}-{}", file.len(), since.map_or(0, |d| d.as_nanos()))
}

fn unix_seconds<S: Serializer>(at: &SystemTime, reply: S) -> Result<S::Ok, S::Error> {
    let since = at.duration_since(SystemTime::UNIX_EPOCH);
    reply.serialize_u64(since.map_or(0, |d| d.as_secs()))
}

/// The files `<dir>/<name>.<ext>`, the newest first.
pub(crate) fn files(dir: impl AsRef<Path>, ext: &str) -> Vec<Save> {
    let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
    let mut saves: Vec<Save> = all
        .filter_map(|entry| {
            let path = entry.path();
            path.extension().filter(|x| *x == ext)?;
            let file = std::fs::metadata(&path).ok().filter(|f| f.is_file())?;
            Some(Save {
                name: path.file_stem()?.to_str()?.into(),
                bytes: file.len(),
                saved: file.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                rev: rev(&file),
            })
        })
        .collect();
    saves.sort_by(|a, b| b.saved.cmp(&a.saved).then_with(|| a.name.cmp(&b.name)));
    saves
}

#[derive(Serialize)]
pub(crate) struct SavedSolve {
    #[serde(flatten)]
    save: Save,
    players: u8,
}

/// The saved solves for two, three and four players.
pub(crate) async fn solves() -> Result<Json<Vec<SavedSolve>>, ApiError> {
    // Listing a three-player save also reads its header.
    tokio::task::spawn_blocking(|| {
        let of = |players, saves: Vec<Save>| {
            let solve = move |save| SavedSolve { save, players };
            saves.into_iter().map(solve)
        };
        let dir = crate::saves_dir();
        let mut all: Vec<_> = of(2, files(&dir, "gto"))
            .chain(of(3, multiway_api::saved_files()))
            .chain(of(4, files(&dir, "gto4")))
            .collect();
        all.sort_by_key(|s| Reverse(s.save.saved));
        Json(all)
    })
    .await
    .map_err(|e| bad_request(e.to_string()))
}

/// The saved preflop games.
pub(crate) async fn games(State(state): State<Arc<AppState>>) -> Result<Json<Vec<Save>>, ApiError> {
    tokio::task::spawn_blocking(move || Json(files(state.pf_games_dir(), "gtop")))
        .await
        .map_err(|e| bad_request(e.to_string()))
}

// ----- files in use -----

#[derive(Clone, Copy, PartialEq)]
enum Use {
    Written,
    Read,
}

/// The saves being written or read right now, by their `key`.
static IN_USE: Mutex<Vec<(String, Use)>> = Mutex::new(Vec::new());

/// As long as it lives, its save is not deleted.
pub(crate) struct Held(String, Use);

/// To be held until a save is written.
pub(crate) fn writing(file: &Path) -> Held {
    hold(file, Use::Written)
}

/// To be held from before a save is looked for until it is read: a load reads
/// it twice, and the open spot is gone by the second time.
pub(crate) fn reading(file: &Path) -> Held {
    hold(file, Use::Read)
}

fn hold(file: &Path, used: Use) -> Held {
    let key = key(file);
    lock_unpoisoned(&IN_USE).push((key.clone(), used));
    Held(key, used)
}

impl Drop for Held {
    fn drop(&mut self) {
        let mut in_use = lock_unpoisoned(&IN_USE);
        let mine = |(key, used): &(String, Use)| *key == self.0 && *used == self.1;
        if let Some(i) = in_use.iter().position(mine) {
            in_use.swap_remove(i);
        }
    }
}

/// Windows and macOS take names that differ in upper and lower case only for
/// the same file, so they are the same everywhere (as in `same_report`).
fn key(file: &Path) -> String {
    file.to_string_lossy().to_uppercase()
}

// ----- deleting -----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SolveName {
    name: String,
    /// Solves for two, three and four players may have the same name.
    players: u8,
    /// Of the list the user picked it from: only that very file is deleted.
    rev: Option<String>,
}

pub(crate) async fn delete_solve(Json(req): Json<SolveName>) -> Result<Json<Value>, ApiError> {
    tokio::task::spawn_blocking(move || {
        let file = match req.players {
            2 => crate::solve_path(&crate::sanitize_name(&req.name)?)?,
            3 => multiway_api::save_path(&req.name).map_err(bad_request)?,
            4 => multiway4_api::save_path(&req.name)?,
            n => return Err(bad_request(format!("there are no saves for {n} players"))),
        };
        delete(&file, &req.name, req.rev.as_deref())
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GameName {
    name: String,
    rev: Option<String>,
}

pub(crate) async fn delete_game(
    State(state): State<Arc<AppState>>,
    Json(req): Json<GameName>,
) -> Result<Json<Value>, ApiError> {
    tokio::task::spawn_blocking(move || {
        let file = crate::pf_game_path(state.pf_games_dir(), &req.name).map_err(bad_request)?;
        delete(&file, &req.name, req.rev.as_deref())
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
}

/// Deletes a save and what is left of one that was cut off under its name.
/// With `listed`, its `rev` in the list, only if it was not written since.
fn delete(file: &Path, name: &str, listed: Option<&str>) -> Result<Json<Value>, ApiError> {
    // Without the signs no save has in its name it may be that of another one.
    if file.file_stem() != Some(name.as_ref()) {
        return Err(bad_request(format!(
            "GTOpen cannot open or delete a save called \"{name}\": give its file another name first"
        )));
    }
    // held to the end: who wants to save or load it now waits until it is gone
    let in_use = lock_unpoisoned(&IN_USE);
    let this = key(file);
    if let Some((_, used)) = in_use.iter().find(|(key, _)| *key == this) {
        let what = match used {
            Use::Written => "saved",
            Use::Read => "loaded",
        };
        return Err((
            StatusCode::CONFLICT,
            format!("\"{name}\" is being {what} right now: delete it when that is done"),
        ));
    }
    crate::still_there(file, name)?;
    let now = std::fs::metadata(file).map(|file| rev(&file)).ok();
    if listed.is_some() && listed != now.as_deref() {
        return Err((
            StatusCode::CONFLICT,
            format!("\"{name}\" was saved again in the meantime and is not deleted: look at it in the list first"),
        ));
    }
    let size = |file: &Path| std::fs::symlink_metadata(file).map_or(0, |f| f.len());
    let mut freed = size(file);
    crate::delete_file(file)?;
    for rest in leftovers(file) {
        let bytes = size(&rest);
        if std::fs::remove_file(rest).is_ok() {
            freed += bytes;
        }
    }
    Ok(Json(json!({"ok": true, "freed": freed})))
}

/// The files a save was written to before it had its name, where GTOpen was
/// ended in the middle: `NAME.tmp` with three players, `NAME.gto.tmp` with two,
/// and with four a number after that.
fn leftovers(file: &Path) -> Vec<PathBuf> {
    let name = |file: &Path| key(Path::new(file.file_name().unwrap_or_default()));
    let save = name(file);
    let start = format!("{}.TMP", save.strip_suffix(".GTOMW").unwrap_or(&save));
    let is_left = |file: &PathBuf| {
        let name = name(file);
        let number = name.strip_prefix(&start);
        number.is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
    };
    let dir = file.parent().and_then(|dir| std::fs::read_dir(dir).ok());
    let all = dir.into_iter().flatten().flatten();
    all.map(|entry| entry.path()).filter(is_left).collect()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::SaveRequest;

    /// A folder of a test's own.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Folder {
            let name = format!("gtopen-saves-{name}-{}", std::process::id());
            let dir = std::env::temp_dir().join(name);
            std::fs::create_dir_all(&dir).unwrap();
            Folder(dir)
        }

        fn put(&self, name: &str, bytes: usize) -> PathBuf {
            let file = self.0.join(name);
            std::fs::write(&file, vec![0; bytes]).unwrap();
            file
        }

        fn has(&self, name: &str) -> bool {
            self.0.join(name).exists()
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_list_tells_size_and_time_the_newest_first() {
        let d = Folder::new("list");
        for (name, bytes, at) in [
            ("older.gto", 3, 1_700_000_000),
            ("newer.gto", 4000, 1_800_000_000),
            ("as new.gto", 0, 1_800_000_000),
            ("newer.gto4", 5, 1_900_000_000),
            ("newer.gto.tmp", 5, 1_900_000_000),
        ] {
            let file = std::fs::File::options()
                .write(true)
                .open(d.put(name, bytes));
            let at = SystemTime::UNIX_EPOCH + Duration::from_secs(at);
            file.unwrap().set_modified(at).unwrap();
        }
        std::fs::create_dir(d.0.join("folder.gto")).unwrap();
        let line = |name: &str, bytes: u64, at: u64| {
            let rev = format!("{bytes}-{at}000000000");
            json!({"name": name, "bytes": bytes, "saved": at, "rev": rev})
        };
        assert_eq!(
            json!(files(&d.0, "gto")),
            json!([
                line("as new", 0, 1_800_000_000),
                line("newer", 4000, 1_800_000_000),
                line("older", 3, 1_700_000_000),
            ])
        );
        assert!(files(d.0.join("none"), "gto").is_empty());
    }

    /// Each kind of save has its own name for the file it is written to first.
    #[test]
    fn what_is_left_of_a_cut_off_save_goes_with_it() {
        let d = Folder::new("left");
        let kinds = [
            ("a.b c.gto", "a.b c.gto.tmp"),
            ("a.b c.gtomw", "a.b c.tmp"),
            ("a.b c.gto4", "a.b c.gto4.tmp812-3"),
            ("a.b c.gtop", "a.b c.gtop.tmp"),
        ];
        let stay = [
            "a.gto",
            "a.gto.tmp",
            "a.b c.gto.tmp1.gto",
            "a.b c.gto.tmp old",
            "a.b c.gtomw.tmp", // of a save called "a.b c.gtomw"
            "2 a.b c.gto.tmp",
        ];
        for name in kinds.iter().flat_map(|k| [k.0, k.1]).chain(stay) {
            d.put(name, 10);
        }
        for (i, (save, left)) in kinds.iter().enumerate() {
            let Json(reply) = delete(&d.0.join(save), "a.b c", None).unwrap();
            assert_eq!(reply, json!({"ok": true, "freed": 20}));
            assert!(!d.has(save) && !d.has(left), "{save}");
            assert!(kinds[i + 1..].iter().all(|k| d.has(k.0) && d.has(k.1)));
        }
        assert!(stay.iter().all(|name| d.has(name)));
    }

    /// Another window saves under the name while the question is open.
    #[test]
    fn a_save_that_was_written_over_since_the_list_is_not_deleted() {
        let d = Folder::new("rev");
        let file = d.put("K72.gto", 10);
        let at = |nanos| {
            let at = SystemTime::UNIX_EPOCH + Duration::new(1_800_000_000, nanos);
            let file = std::fs::File::options().write(true).open(&file).unwrap();
            file.set_modified(at).unwrap();
        };
        let listed = || files(&d.0, "gto").remove(0).rev;
        at(100);
        let old = listed();
        at(900); // within the same second, and as large
        let (code, words) = delete(&file, "K72", Some(&old)).unwrap_err();
        assert!(code == StatusCode::CONFLICT && words.contains("saved again"));
        at(100);
        d.put("K72.gto", 11);
        at(100);
        assert!(delete(&file, "K72", Some(&old)).is_err() && file.exists());
        let _ = delete(&file, "K72", Some(&listed())).unwrap();
        assert!(!file.exists());
    }

    #[test]
    fn a_save_that_is_written_or_read_is_not_deleted() {
        let d = Folder::new("busy");
        let (file, _) = (d.put("K72.gto", 10), d.put("K72.gto.tmp", 10));
        let refused = |name: &str| {
            let (code, words) = delete(&d.0.join(format!("{name}.gto")), name, None).unwrap_err();
            assert!(code == StatusCode::CONFLICT, "{words}");
            assert!(d.has("K72.gto") && d.has("K72.gto.tmp"));
            words
        };
        let save = writing(&file);
        assert_eq!(
            refused("K72"),
            "\"K72\" is being saved right now: delete it when that is done"
        );
        refused("k72"); // one file with the other on Windows and a Mac
        let _ = delete(&d.put("K73.gto", 10), "K73", None).unwrap();
        drop(save);
        // two windows open it
        let (one, two) = (reading(&file), reading(&file));
        drop(one);
        assert_eq!(
            refused("K72"),
            "\"K72\" is being loaded right now: delete it when that is done"
        );
        drop(two);
        assert_eq!(delete(&file, "K72", None).unwrap().0["freed"], 20);
        let (_, words) = delete(&file, "K72", None).unwrap_err();
        assert_eq!(words, "\"K72\" is not there any more");
    }

    /// A load reads the file twice and drops the open solve in between, and a
    /// save that waits for the solver has the name already.
    #[tokio::test]
    async fn saves_and_loads_hold_their_file_to_the_end() {
        let name = format!("held {}", std::process::id());
        let menu = json!({"bet": "", "raise": "", "donk": ""});
        let spot = json!({
            "board": "Ks9d4c2h8d", "range_oop": "AA", "range_ip": "QQ", "starting_pot": 20.0,
            "effective_stack": 30.0, "oop": [menu, menu, menu], "ip": [menu, menu, menu],
        });
        let app = Arc::new(AppState::default());
        let spot = serde_json::from_value(spot).unwrap();
        let _ = crate::build_spot(State(app.clone()), Json(spot))
            .await
            .unwrap();
        let named = || Json(SaveRequest { name: name.clone() });
        let file = crate::solve_path(&name).unwrap();
        let in_use = async || {
            let (start, key) = (Instant::now(), key(&file));
            while !lock_unpoisoned(&IN_USE).iter().any(|(k, _)| *k == key) {
                assert!(start.elapsed() < Duration::from_secs(30), "never in use");
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        };
        let request = || {
            let name = name.clone();
            let (players, rev) = (2, None);
            delete_solve(Json(SolveName { name, players, rev }))
        };

        let solver = {
            let open = lock_unpoisoned(&app.session);
            open.as_ref().unwrap().solver.clone()
        };
        let (let_go, until) = std::sync::mpsc::channel::<()>();
        let (locked, ready) = tokio::sync::oneshot::channel();
        let browsing = tokio::task::spawn_blocking(move || {
            let _solver = lock_unpoisoned(&solver);
            locked.send(()).unwrap();
            let _ = until.recv();
        });
        ready.await.unwrap();
        let save = tokio::spawn(crate::save_solve(State(app.clone()), named()));
        in_use().await;
        let words = request().await.unwrap_err().1;
        assert!(words.contains("is being saved"), "{words}");
        drop(let_go);
        browsing.await.unwrap();
        let _ = save.await.unwrap().unwrap();

        // (the test's lock stands before the open solve is dropped)
        let swap = multiway_api::MW_TEST_LOCK.lock().await;
        let load = tokio::spawn(crate::load_solve(State(app.clone()), named()));
        in_use().await;
        let words = request().await.unwrap_err().1;
        assert!(words.contains("is being loaded"), "{words}");
        drop(swap);
        let _ = load.await.unwrap().unwrap();

        let freed = request().await.unwrap().0["freed"].as_u64().unwrap();
        assert!(freed > 0 && !file.exists());
        assert!(lock_unpoisoned(&app.session).is_some(), "it stays open");
    }

    #[test]
    fn a_file_another_program_has_open_is_said_in_plain_words() {
        let words = crate::not_deleted(&std::io::Error::from_raw_os_error(32));
        assert!(words.starts_with("another program has this file open"));
    }
}
