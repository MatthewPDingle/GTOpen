//! The play from before the locks (`without_locks.rs`), over the routes that
//! Browse uses.
use super::multiway4_tests::{actions, close, hu, read, river, routes, send, three, Files};
use super::*;
use serde_json::{json, Value};

fn app() -> Router {
    let state = Arc::new(AppState::default());
    let two_players = Router::new()
        .route("/api/node", post(get_node))
        .route("/api/lock", post(lock_node))
        .route("/api/locks/clear", post(clear_locks))
        .route("/api/profile_locks", post(profile_locks))
        .route("/api/trust", post(set_trust))
        .route("/api/hand_runouts", post(hand_runouts))
        .with_state(state.clone());
    routes(&state, 1_000_000, 256.).merge(two_players)
}

/// The routes of a spot with so many players.
struct Spot<'a>(&'a Router, &'static str);

impl Spot<'_> {
    async fn send(&self, route: &str, body: Value) -> Value {
        send(self.0, &format!("{}/{route}", self.1), body).await
    }

    async fn status(&self) -> Value {
        read(self.0, &format!("{}/status", self.1)).await
    }

    /// What the status says of the play without locks.
    async fn says(&self) -> Value {
        self.status().await["without_locks"].clone()
    }

    async fn solve(&self, rounds: u32) -> Value {
        let ask = json!({"max_iterations": rounds, "target_exploit_pct": 0.0});
        self.send("solve", ask).await;
        for _ in 0..3000 {
            let st = self.status().await;
            if st["state"] != "running" {
                assert_eq!(st["error"], "", "{st}");
                return st;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("the solve does not end");
    }

    /// How often every hand takes each action at the first two decisions, in
    /// the solve and before its locks.
    async fn plays(&self) -> (Vec<f64>, Vec<f64>) {
        let (mut now, mut old) = (vec![], vec![]);
        for path in [&[][..], &[0]] {
            let ask = json!({"path": actions(path), "also_without_locks": "if_quick"});
            let view = self.send("node", ask).await;
            now.extend(shares(&view));
            if let Some(view) = view.get("without_locks") {
                assert_eq!(view["locked"], false);
                old.extend(shares(view));
            }
        }
        (now, old)
    }

    async fn lock(&self, path: &[usize], freqs: [f64; 2]) {
        let mode = json!({"kind": "range", "freqs": freqs});
        let ask = json!({"path": actions(path), "mode": mode});
        self.send("lock", ask).await;
    }
}

fn shares(view: &Value) -> Vec<f64> {
    let actor = view["player"].as_u64().unwrap() as usize;
    let hands = view["players"][actor]["hands"].as_array().unwrap().iter();
    let shares = hands.flat_map(|hand| hand["strategy"].as_array().into_iter().flatten());
    shares.map(|x| x.as_f64().unwrap()).collect()
}

fn apart(a: &[f64], b: &[f64]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b).abs())
        .fold(0., f64::max)
}

async fn kept_through_locks_and_a_save(api: &'static str, game: Value, file: &str) {
    let app = app();
    let name = format!("without-locks-{}", std::process::id());
    let _cleanup = Files(vec![saves_dir().join(file.replace('*', &name))]);
    let spot = Spot(&app, api);
    spot.send("spot", game).await;
    let first = spot.solve(60).await;
    let (before, none) = spot.plays().await;
    assert!(first["without_locks"].is_null() && none.is_empty());

    // a lock alone changes nothing: the solve after it does
    spot.lock(&[], [0.1, 0.9]).await;
    assert!(spot.says().await.is_null() && spot.plays().await.1.is_empty());

    // several solves and locks later it is still the one before them all
    let held = spot.status().await["tree"]["arena_mb"].as_f64().unwrap();
    for lock in [None, Some([0.7, 0.3])] {
        if let Some(freqs) = lock {
            spot.lock(&[0], freqs).await;
        }
        let st = spot.solve(40).await;
        let pct = st["without_locks"]["kept"]["pct"].as_f64();
        assert_eq!(pct, first["exploit_pct"].as_f64());
        assert!(st["tree"]["arena_mb"].as_f64().unwrap() > held);
        let (now, old) = spot.plays().await;
        assert!(apart(&old, &before) < 1e-3);
        assert!(apart(&now, &before) > 0.1);
    }

    // a save has both
    let (was, _) = spot.plays().await;
    spot.send("save", json!({"name": name})).await;
    spot.send("load", json!({"name": name})).await;
    assert!(spot.says().await["kept"]["pct"].is_number());
    let (now, old) = spot.plays().await;
    assert!(apart(&old, &before) < 0.02);
    assert!(apart(&now, &was) < 0.02);

    // and a solve without locks has nothing to show beside it
    spot.send("locks/clear", json!({})).await;
    assert!(spot.solve(20).await["without_locks"].is_null());
    assert!(spot.plays().await.1.is_empty());
}

#[tokio::test]
async fn two_players_keep_the_play_without_locks() {
    kept_through_locks_and_a_save("/api", hu(), "*.gto").await;
}

#[tokio::test]
async fn three_and_four_players_keep_the_play_without_locks() {
    let _guard = multiway_api::MW_TEST_LOCK.lock().await;
    close().await;
    kept_through_locks_and_a_save("/api/mw", three(), "3way/*.gtomw").await;
    kept_through_locks_and_a_save("/api/mw4", river(), "*.gto4").await;
    close().await;
}

/// The dial starts the averages again at once, not with the next solve.
#[tokio::test]
async fn trust_keeps_the_play_before_it_starts_the_averages_again() {
    let app = app();
    let spot = Spot(&app, "/api");
    spot.send("spot", hu()).await;
    spot.solve(60).await;
    let (before, _) = spot.plays().await;
    let stats = json!({"cbet": [80, 70, 70], "fold_to_bet": [70, 70, 70],
        "raise_bet": 5, "donk": 5, "bet_size": "min"});
    let model = json!({"player": 1, "stats": stats});
    spot.send("profile_locks", model).await;
    spot.send("trust", json!({"trust": 0.5})).await;
    assert!(spot.says().await["kept"].is_object());
    spot.solve(20).await;
    assert!(apart(&spot.plays().await.1, &before) < 1e-3);
}

/// RUNOUTS follows the same switch.
#[tokio::test]
async fn one_hand_on_every_runout_reads_the_same_play() {
    let app = app();
    let spot = Spot(&app, "/api");
    let mut turn = hu();
    turn["board"] = json!("Ks9d4c2h");
    spot.send("spot", turn).await;
    spot.solve(40).await;
    let map = async |without_locks: bool| {
        let ask = json!({"path": [], "player": 0, "hand": "AsAh", "without_locks": without_locks});
        spot.send("hand_runouts", ask).await["put_in"].clone()
    };
    let before = map(false).await;
    spot.lock(&[], [0.0, 1.0]).await;
    spot.solve(20).await;
    let numbers = |map: Value| -> Vec<f64> {
        let cells = map.as_array().unwrap().iter();
        cells.map(|x| x.as_f64().unwrap_or(-1.)).collect()
    };
    let (kept, now) = (numbers(map(true).await), numbers(map(false).await));
    let before = numbers(before);
    assert!(apart(&kept, &before) < 0.05);
    assert!(apart(&now, &before) > 1.0);
}

/// Without the memory for a copy the status says so, and keeps saying it. The
/// cap is a variable of the whole process, so this runs in one of its own.
#[test]
fn no_memory_for_it_is_said() {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "without_locks_tests::no_memory_child"])
        .args(["--ignored", "--nocapture"])
        .env("SOLVER_GPU", "0")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    let all = format!("{said}{}", String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success() && said.contains("1 passed"), "{all}");
}

#[tokio::test]
#[ignore = "invoked by no_memory_for_it_is_said"]
async fn no_memory_child() {
    let app = app();
    let spot = Spot(&app, "/api");
    spot.send("spot", hu()).await;
    spot.solve(20).await;
    std::env::set_var("SOLVER_MEM_MB", "0.000001");
    for lock in [[0.1, 0.9], [0.5, 0.5]] {
        spot.lock(&[], lock).await;
        let st = spot.solve(20).await;
        let mb = st["without_locks"]["no_room"]["mb"].as_f64();
        assert!(mb.is_some_and(|mb| mb > 0.), "{st}");
    }
    spot.send("locks/clear", json!({})).await;
    assert_eq!(spot.solve(20).await["without_locks"], Value::Null);
}
