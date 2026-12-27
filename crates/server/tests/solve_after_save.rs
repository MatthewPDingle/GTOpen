//! SAVE has the solver until its file is written, which takes a while for a
//! big spot. SOLVE waits for that, but not with the open spot in hand: every
//! request of Browse asks for it, on one of the few threads that answer the
//! whole page.
#![cfg(unix)] // (Windows has no pipes among its files)

mod mw_server;

use mw_server::Server;
use serde_json::{json, Value};
use std::fs::{File, OpenOptions};
use std::io::Read;
use std::time::Duration;

/// A turn for two players or for three. Its save is more than a pipe holds.
fn spot(players: usize) -> Value {
    let wide = "22+,A2s+,K7s+,Q8s+,J8s+,T8s+,97s+,87s,76s,65s,A9o+,KTo+,QJo";
    let row = json!({"bet": "33 75", "raise": "60", "donk": ""});
    if players == 3 {
        let narrow = "88+,ATs+,KTs+,QTs+,JTs,T9s,98s,AQo+,KQo";
        let row = json!({"bet": "75", "raise": ""});
        return json!({
            "board": "Ks9d4c7h", "ranges": [narrow, narrow, narrow], "starting_pot": 30,
            "stacks": [60, 60, 60], "sizes": [row, row, row],
        });
    }
    json!({
        "board": "Ks9d4c7h", "range_oop": wide, "range_ip": wide,
        "starting_pot": 30, "effective_stack": 100, "oop": [row, row, row], "ip": [row, row, row],
    })
}

#[test]
fn the_page_is_answered_while_a_solve_waits_for_a_save() {
    let s = Server::start_with("solve-after-save", &[("TOKIO_WORKER_THREADS", "2")]);
    // (next to nothing is solved: one round, and what is wrong with the other is
    // seen after the wait)
    let (one_round, no_model) = (
        json!({"algorithm": "dcfr", "engine": "cpu", "max_iterations": 1}),
        json!({"sweep": []}),
    );
    for (api, players, file, solve) in [
        ("/api/mw", 3, "saves/3way/big.tmp", one_round),
        ("/api", 2, "saves/big.gto.tmp", no_model),
    ] {
        let at = |call: &str| format!("{api}/{call}");
        s.post(&at("spot"), spot(players));
        // the save goes into a pipe: it is not done before this test has read it
        let pipe = s.dir.join(file);
        std::fs::create_dir_all(pipe.parent().unwrap()).unwrap();
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        let (answered, saved) = std::thread::scope(|scope| {
            scope.spawn(|| {
                s.try_post(&at("save"), json!({"name": "big"}));
                // (should it have gone elsewhere, nobody waits for it below)
                OpenOptions::new().write(true).open(&pipe).ok();
            });
            let mut written = File::open(&pipe).unwrap(); // (waits until the save is there)
            scope.spawn(|| s.try_post(&at("solve"), solve));
            std::thread::sleep(Duration::from_millis(200));
            for _ in 0..3 {
                scope.spawn(|| s.post(&at("node"), json!({"path": []})));
            }
            std::thread::sleep(Duration::from_millis(200));
            let (tell, told) = std::sync::mpsc::channel();
            let (s, status) = (&s, at("status"));
            scope.spawn(move || tell.send(s.get(&status)));
            let answered = told.recv_timeout(Duration::from_secs(15)).is_ok();
            let mut save = Vec::new();
            written.read_to_end(&mut save).unwrap();
            (answered, save.len())
        });
        assert!(
            saved > 200_000,
            "{api}: a save of {saved} bytes is done at once"
        );
        assert!(answered, "{api}: no answer until the save was done");
    }
}
