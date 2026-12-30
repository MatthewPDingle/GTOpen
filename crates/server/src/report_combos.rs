//! The two flop decisions already read in full by board_read. Keep only hands
//! that can actually get there. A click reads a few boards at a time, without
//! adding hands to the report cache or touching the open solve.

use std::{
    fs::File,
    io::Read,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

use axum::Json;
use serde::Deserialize;
use solver::{query::HandView, NodeView, NUM_COMBOS};

use super::{bad_request, report_lines_dir, ApiError, BoardErr};

/// File name and check against a damaged file (FNV-1a). A new report under
/// the same name cannot give a click on the old one different numbers.
fn id(bytes: &[u8]) -> String {
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    });
    format!("{hash:016x}")
}

/// Shares in hundredths of a percent, like the CSV. Keep reach, compatible
/// opponent mass and EVs in the solver's own units and precision.
fn share(x: Option<f32>) -> [u8; 2] {
    x.filter(|x| x.is_finite())
        .map_or(u16::MAX, |x| (f64::from(x) * 10000.).round() as u16)
        .to_le_bytes()
}

/// GTC1, actor, number of actions, two u16 hand counts. Then each player's
/// hands, 16 bytes each, plus 6 per action for the actor. Little endian.
/// The browser reads these same bytes in web/js/report_csv.js.
fn encode(view: &NodeView) -> Vec<u8> {
    let actor = view.player.expect("a decision") as usize;
    let actions = view.actions.len();
    let live = |h: &&HandView| h.reach > 0.0 && h.valid > 1e-9;
    let counts = view
        .players
        .each_ref()
        .map(|p| p.hands.iter().filter(live).count());
    let size = 10 + 16 * (counts[0] + counts[1]) + 6 * actions * counts[actor];
    let mut data = Vec::with_capacity(size);
    data.extend(b"GTC1");
    data.extend([actor as u8, actions as u8]);
    for count in counts {
        data.extend((count as u16).to_le_bytes());
    }
    for (p, player) in view.players.iter().enumerate() {
        for h in player.hands.iter().filter(live) {
            data.extend([h.c1, h.c2]);
            data.extend(h.reach.to_le_bytes());
            data.extend(h.valid.to_le_bytes());
            data.extend(h.ev.unwrap_or(f32::NAN).to_le_bytes());
            data.extend(share(h.eq));
            if p == actor {
                let plays = h.strategy.as_ref().expect("actor's strategy");
                let evs = h.evs.as_ref().expect("actor's action EVs");
                for (&play, &ev) in plays.iter().zip(evs) {
                    data.extend(share(Some(play)));
                    data.extend(ev.unwrap_or(f32::NAN).to_le_bytes());
                }
            }
        }
    }
    debug_assert_eq!(data.len(), size);
    data
}

static NEXT_TMP: AtomicU64 = AtomicU64::new(0);

pub(super) fn save(dir: &Path, view: &NodeView) -> Result<String, BoardErr> {
    let data = encode(view);
    let key = id(&data);
    let path = dir.join(format!("{key}.combos"));
    if std::fs::read(&path).is_ok_and(|existing| existing == data) {
        return Ok(key);
    }
    let fail = |e| BoardErr::Failed(format!("{}: writing combos: {e}", view.board.concat()));
    let tmp = dir.join(format!(
        "{key}.{}.{}.tmp",
        std::process::id(),
        NEXT_TMP.fetch_add(1, Ordering::Relaxed)
    ));
    if let Err(e) = std::fs::write(&tmp, &data) {
        let _ = std::fs::remove_file(&tmp);
        return Err(fail(e));
    }
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        if std::fs::read(&path).is_ok_and(|existing| existing == data) {
            return Ok(key);
        }
        return Err(fail(e));
    }
    Ok(key)
}

#[derive(Deserialize)]
pub(super) struct Request {
    name: String,
    ids: Vec<String>,
}

/// Return the requested files in display order. Never accept a path, and
/// bound both the batch and the size of each file, even for a broken save.
fn read(req: Request) -> Result<Vec<u8>, ApiError> {
    const LIMIT: usize = 10 + NUM_COMBOS * (32 + 6 * u8::MAX as usize);
    let dir = report_lines_dir(&req.name).map_err(bad_request)?;
    if !(1..=8).contains(&req.ids.len()) {
        return Err(bad_request("ask for 1 to 8 flops at a time"));
    }
    let missing = |_| bad_request("Combo data is missing. Reopen the report or run it again.");
    let damaged = || bad_request("Damaged combo data. Run the report again.");
    // Allocate just the payload of this batch, even if every hand is live.
    let mut files = Vec::with_capacity(req.ids.len());
    let mut total = 0;
    for key in req.ids {
        if key.len() != 16
            || !key
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(bad_request("invalid combo file number"));
        }
        let file = File::open(dir.join(format!("{key}.combos"))).map_err(missing)?;
        let len = file.metadata().map_err(missing)?.len();
        if !(10..=LIMIT as u64).contains(&len) {
            return Err(damaged());
        }
        total += len as usize;
        files.push((file, key, total));
    }
    let mut data = vec![0; total];
    let mut start = 0;
    for (mut file, key, end) in files {
        let bytes = &mut data[start..end];
        file.read_exact(bytes).map_err(missing)?;
        if id(bytes) != key {
            return Err(damaged());
        }
        start = end;
    }
    Ok(data)
}

pub(super) async fn get(Json(req): Json<Request>) -> Result<Vec<u8>, ApiError> {
    tokio::task::spawn_blocking(move || read(req))
        .await
        .map_err(|e| bad_request(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        report_delete, report_lines, report_path, solve_board, write_report, AppState,
        ReportLinesRequest, ReportName, ReportRequest, StoragePolicy,
    };
    use axum::extract::State;
    use serde_json::json;
    use std::{
        fs,
        sync::{atomic::AtomicBool, Arc},
    };

    #[test]
    fn bounded_requests_and_missing_numbers() {
        let bad = |ids| {
            read(Request {
                name: "test".into(),
                ids,
            })
            .unwrap_err()
            .1
        };
        assert!(bad(vec![]).contains("1 to 8"));
        assert!(bad(vec!["0123456789abcdef".into(); 9]).contains("1 to 8"));
        assert!(bad(vec!["../outside000000".into()]).contains("invalid"));
        assert!(bad(vec!["0123456789ABCDEF".into()]).contains("invalid"));
        assert_eq!(share(Some(0.87654)), 8765u16.to_le_bytes());
        assert_eq!(share(Some(0.0)), [0, 0]);
        assert_eq!(share(None), [255, 255]);
    }

    fn request() -> ReportRequest {
        let name = format!("report_combos_{}", std::process::id());
        let row = |bet: &str| json!({"bet": bet, "raise": "", "donk": ""});
        let menu = [row("50"), row(""), row("")];
        serde_json::from_value(json!({"name": name, "spot": {
            "board": "AcKd4h", "starting_pot": 10, "effective_stack": 40, "oop": menu, "ip": menu,
            "range_oop": "AsKs,AdKh,QsQh", "range_ip": "QsQh"
        }}))
        .unwrap()
    }

    #[test]
    fn no_hands_after_a_check_that_is_never_made() {
        use solver::{LockMode, PathStep, Solver, Spot};
        let cfg = request().spot.to_spot_config().unwrap();
        let mut solver = Solver::new(Arc::new(Spot::new(cfg).unwrap()));
        let bet = LockMode::Range {
            freqs: vec![0., 1.],
        };
        solver.lock_node(&[], bet, "always bet".into()).unwrap();
        let view = solver.node_view(&[PathStep::Action { index: 0 }]).unwrap();
        assert!(view.players[0].hands.iter().all(|h| h.reach == 0.));
        assert!(view.players[1].hands.iter().all(|h| h.valid == 0.));
        assert_eq!(encode(&view), b"GTC1\x01\x02\x00\x00\x00\x00");

        let dir = std::env::temp_dir().join(format!(
            "gtopen_report_combos_atomic_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let key = save(&dir, &view).ok().unwrap();
        assert_eq!(save(&dir, &view).ok().unwrap(), key);
        let path = dir.join(format!("{key}.combos"));
        fs::write(&path, b"corrupt").unwrap();
        assert_eq!(save(&dir, &view).ok().unwrap(), key);
        assert_eq!(fs::read(&path).unwrap(), b"GTC1\x01\x02\x00\x00\x00\x00");
        assert!(fs::read_dir(&dir).unwrap().filter_map(Result::ok).all(|e| e
            .path()
            .extension()
            .and_then(|s| s.to_str())
            == Some("combos")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_saved_flop_keeps_the_two_decisions_apart_from_its_lines() {
        let req = request();
        let name = req.name.clone();
        let board = &req.spot.board;
        let path = report_path(&name).unwrap();
        let dir = report_lines_dir(&name).unwrap();
        assert!(!path.exists() && !dir.exists());
        fs::create_dir_all(&dir).unwrap();
        let Ok(solved) = solve_board(
            &AtomicBool::new(false),
            &req.spot,
            board,
            None,
            1,
            0.1,
            StoragePolicy::Auto,
            1000.,
            Some(&dir),
            false,
            None,
            None,
        ) else {
            panic!("could not solve the flop")
        };
        let mut row = solved.row(board, 4);
        let key = |tag: &str| row[tag]["combos"].as_str().unwrap().to_owned();
        let (root, reply) = (key("root"), key("vs_check"));
        let batch = |ids| Request {
            name: name.clone(),
            ids,
        };
        let data = get(Json(batch(vec![root.clone(), reply.clone()])))
            .await
            .unwrap();
        // QsQh can meet no opposing hand in the first range. Two hands act
        // with two actions each. The other range has one hand and no actions.
        assert_eq!(&data[..10], b"GTC1\x00\x02\x02\x00\x01\x00");
        assert_eq!(&data[10 + 3 * 16 + 4 * 6..][..6], b"GTC1\x01\x02");
        let float = |i| f32::from_le_bytes(data[i..i + 4].try_into().unwrap());
        assert_eq!((float(12), float(16)), (1., 1.));
        let ev = (float(20) + float(48)) / 2.;
        assert!((ev as f64 - row["players"][0]["ev"].as_f64().unwrap()).abs() < 1e-5);
        // Check then bet, each frequency followed by that action's EV.
        let check = u16::from_le_bytes([data[26], data[27]]) as f32 / 10000.;
        assert!((check * float(28) + (1. - check) * float(34) - float(20)).abs() < 0.001);

        // A missing or damaged file fails the whole download. A report
        // without either reference can still open and supply Global %.
        fs::remove_file(dir.join(format!("{reply}.combos"))).unwrap();
        assert!(read(batch(vec![root.clone(), reply]))
            .unwrap_err()
            .1
            .contains("missing"));
        fs::write(dir.join(format!("{root}.combos")), [0; 10]).unwrap();
        assert!(read(batch(vec![root])).unwrap_err().1.contains("Damaged"));
        for tag in ["root", "vs_check"] {
            row[tag].as_object_mut().unwrap().remove("combos");
        }
        write_report(&path, &req, &[row], true).unwrap();
        let state = State(Arc::new(AppState::default()));
        let line = ReportLinesRequest {
            name: name.clone(),
            line: "a0".into(),
        };
        let lines = report_lines(state.clone(), Json(line)).await.unwrap().0;
        assert_eq!(lines["rows"][0]["root_w"], 2.);
        assert!(lines["rows"][0]["s"]["combos"].is_null());
        let _ = report_delete(state, Json(ReportName { name }))
            .await
            .unwrap();
        assert!(!dir.exists());
    }
}
