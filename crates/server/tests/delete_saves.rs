//! The lists of saves with the size and time of each, and deleting one, over
//! HTTP against servers of their own.

mod mw_server;

use std::{
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

use mw_server::Server;
use serde_json::{json, Value};

const NAME: &str = "K72 btn vs bb";

/// The number of players of each save in the list.
fn players(s: &Server) -> Vec<u64> {
    let list = s.get("/api/saves");
    let saves = list.as_array().unwrap().iter();
    saves
        .map(|save| save["players"].as_u64().unwrap())
        .collect()
}

fn made_at(file: &Path, seconds: u64) {
    let file = fs::File::options().write(true).open(file).unwrap();
    let at = SystemTime::UNIX_EPOCH + Duration::from_secs(seconds);
    file.set_modified(at).unwrap();
}

#[test]
fn every_kind_of_save_is_listed_and_deleted() {
    let s = Server::start("delete-saves");
    let row = json!({"bet": "", "raise": "", "donk": ""});
    let two = json!({
        "board": "Ks9d4c7h2s", "range_oop": "AA", "range_ip": "QQ",
        "starting_pot": 30, "effective_stack": 60, "oop": [row, row, row], "ip": [row, row, row],
    });
    let none = json!({"bet": "", "raise": ""});
    let ranges = ["AA", "QQ", "JJ", "TT"];
    let more = |n: usize| {
        json!({
            "board": "Ks9d4c7h2s", "ranges": ranges[..n],
            "starting_pot": 30, "stacks": vec![60; n], "sizes": [none, none, none],
        })
    };
    for (api, spot) in [("/api", two), ("/api/mw", more(3)), ("/api/mw4", more(4))] {
        s.post(&format!("{api}/spot"), spot);
        s.post(&format!("{api}/save"), json!({ "name": NAME }));
    }
    let saves = s.dir.join("saves");
    let kinds = [
        (2, "gto", "gto.tmp"),
        (4, "gto4", "gto4.tmp71-0"),
        (3, "gtomw", "tmp"),
    ];
    let file = |players: u64, ext: &str| {
        let dir = saves.join(if players == 3 { "3way" } else { "" });
        dir.join(format!("{NAME}.{ext}"))
    };
    for (age, (n, ext, _)) in kinds.iter().enumerate() {
        made_at(&file(*n, ext), 1_800_000_000 - age as u64);
    }
    assert_eq!(players(&s), [2, 4, 3], "the newest first");

    let gone = format!("\"{NAME}\" is not there any more");
    for (age, (n, ext, left)) in kinds.iter().enumerate() {
        let (file, left) = (file(*n, ext), file(*n, left));
        let bytes = fs::metadata(&file).unwrap().len();
        let first = s.get("/api/saves")[0].clone();
        let saved = 1_800_000_000 - age as u64;
        let rev = format!("{bytes}-{saved}000000000");
        let line = json!({"name": NAME, "players": n, "bytes": bytes, "saved": saved, "rev": rev});
        assert_eq!(first, line);
        fs::write(&left, "cut off").unwrap();
        let old = json!({"name": NAME, "players": n, "rev": format!("{rev}1")});
        assert_eq!(s.refused("/api/saves/delete", old).0, 409, "saved again");
        assert!(file.exists() && left.exists());
        let this = json!({"name": NAME, "players": n, "rev": rev});
        let reply = s.post("/api/saves/delete", this.clone());
        assert_eq!(reply, json!({"ok": true, "freed": bytes + 7}));
        assert!(!file.exists() && !left.exists());
        assert_eq!(players(&s), [2, 4, 3][age + 1..], "the others stay");
        let (code, words) = s.refused("/api/saves/delete", this);
        assert_eq!((code, words.as_str()), (400, gone.as_str()));
    }
    let open = s.get("/api/mw4/status");
    assert!(open["tree"].is_object(), "the open spot stays open");

    // a saved game is listed without a look inside
    let dir = saves.join("preflop");
    fs::create_dir_all(&dir).unwrap();
    for (name, at) in [("older", 1_700_000_000), (NAME, 1_800_000_000)] {
        let file = dir.join(format!("{name}.gtop"));
        fs::write(&file, name).unwrap();
        made_at(&file, at);
    }
    fs::write(dir.join(format!("{NAME}.gtop.tmp")), "cut off").unwrap();
    let line = |name: &str, bytes: u64, at: u64| {
        let rev = format!("{bytes}-{at}000000000");
        json!({"name": name, "bytes": bytes, "saved": at, "rev": rev})
    };
    let (older, line) = (
        line("older", 5, 1_700_000_000),
        line(NAME, 13, 1_800_000_000),
    );
    assert_eq!(s.get("/api/preflop/saves"), json!([line, older]));
    let old = json!({"name": NAME, "rev": older["rev"]});
    assert_eq!(s.refused("/api/preflop/saves/delete", old).0, 409);
    let this = json!({ "name": NAME });
    let reply = s.post("/api/preflop/saves/delete", this.clone());
    assert_eq!(reply, json!({"ok": true, "freed": 20}));
    assert_eq!(s.get("/api/preflop/saves"), json!([older]));
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    let (code, words) = s.refused("/api/preflop/saves/delete", this);
    assert_eq!((code, words.as_str()), (400, gone.as_str()));
}

/// Whatever a name holds: only the save of exactly this name goes, and no file
/// in another folder or with another ending.
#[test]
fn nothing_but_a_save_is_deleted() {
    let s = Server::start("delete-saves-names");
    let mut files = vec![];
    for dir in ["", "saves", "saves/a", "saves/3way", "saves/preflop"] {
        fs::create_dir_all(s.dir.join(dir)).unwrap();
        for ext in ["gto", "gto4", "gtomw", "gtop", "json"] {
            for name in ["ab", "b"] {
                let file = s.dir.join(dir).join(format!("{name}.{ext}"));
                fs::write(&file, "x").unwrap();
                files.push(file);
            }
        }
    }
    let delete = |name: &str| -> Vec<(&str, Value)> {
        let solve = |n: u8| ("/api/saves/delete", json!({"name": name, "players": n}));
        let game = ("/api/preflop/saves/delete", json!({ "name": name }));
        vec![solve(2), solve(3), solve(4), game]
    };
    let whole = s.dir.join("b").to_string_lossy().into_owned();
    for name in [
        "../ab",
        "../b",
        "..\\b",
        "../../saves/b",
        "./b",
        "a/b",
        "a\\b",
        "/b",
        "a/../b",
        &whole,
        "b.gto",
        "b.json",
        "b\0",
        "a:b",
        " b",
        "b ",
        "",
        " ",
        ".",
        "..",
        "CON",
        "nul",
    ] {
        for (path, body) in delete(name) {
            assert_eq!(s.refused(path, body).0, 400, "{path} {name:?}");
        }
    }
    for players in [0, 1, 5] {
        let body = json!({"name": "b", "players": players});
        assert_eq!(s.refused("/api/saves/delete", body).0, 400);
    }
    assert!(files.iter().all(|file| file.exists()));

    for (path, body) in delete("b") {
        s.post(path, body);
    }
    files.retain(|file| !file.exists());
    let gone = [
        "saves/b.gto",
        "saves/b.gto4",
        "saves/3way/b.gtomw",
        "saves/preflop/b.gtop",
    ];
    assert_eq!(files, gone.map(|file| s.dir.join(file)));
}
