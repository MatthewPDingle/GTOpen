use std::io::Read;

use solver::share::Table;

use super::*;

fn temp(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gtopen-share-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A small pot with short stacks behind, so its pool solve is quick.
fn situation() -> Situation {
    let mut oop = vec![0f32; 169];
    let mut ip = vec![0f32; 169];
    for k in 0..169 {
        if k % 3 == 0 {
            oop[k] = if k % 2 == 0 { 1.0 } else { 0.415 };
        }
        if k % 4 == 1 {
            ip[k] = if k % 3 == 0 { 0.73 } else { 1.0 };
        }
    }
    Situation {
        range: [oop, ip],
        pot_bb: 40.0,
        stack_bb: 12.0,
        rake_pct: 0.05,
        rake_cap_bb: 3.0,
        pot_type: "3bet".into(),
        seats: ["BB".into(), "BTN".into()],
        table: Table {
            players: 6,
            stack_bb: 32.0,
            ante_bb: 0.0,
            straddle: false,
        },
    }
}

fn spot_of(s: &Situation, board: &str) -> SpotRequest {
    serde_json::from_value(serde_json::json!({
        "board": board,
        "range_oop": datagen::range_text(&s.range[0]),
        "range_ip": datagen::range_text(&s.range[1]),
        "starting_pot": s.pot_bb,
        "effective_stack": s.stack_bb,
        "rake_pct": 5.0,
        "rake_cap": 3.0,
        "oop": [], "ip": [],
    }))
    .unwrap()
}

fn switched_on(share: &ShareState) -> Settings {
    let s = Settings {
        on: true,
        key: "00112233445566778899aabbccddeeff".into(),
        ..Default::default()
    };
    share.save_settings(&s).unwrap();
    s
}

/// The option to also solve on the pool's bet sizes, ticked.
fn with_pool(share: &ShareState) -> Settings {
    let s = Settings {
        pool: true,
        ..switched_on(share)
    };
    share.save_settings(&s).unwrap();
    s
}

/// The situation's spot with real bet sizes, as a user would set it up.
fn sized_spot(s: &Situation, board: &str) -> SpotRequest {
    let street = serde_json::json!({"bet": "50, 120", "raise": "2.5x", "donk": ""});
    let mut v = serde_json::to_value(spot_of(s, board)).unwrap();
    v["oop"] = serde_json::json!([street, street, street]);
    v["ip"] = serde_json::json!([street, street, street]);
    v["max_raises"] = 2.into();
    serde_json::from_value(v).unwrap()
}

/// Solve a spot as a report solves a flop: (solver, rounds, % of the pot).
fn solved(spot: &SpotRequest) -> (Solver, u32, f64) {
    let built = Spot::new(spot.to_spot_config().unwrap()).unwrap();
    let mut solver = Solver::with_storage(Arc::new(built), Storage::Compressed);
    let stop = AtomicBool::new(false);
    let (iterations, pct, _) = report_solve(&mut solver, 400, 0.4, &stop);
    solver.ensure_symmetric();
    (solver, iterations, pct)
}

fn finished<'a>(
    solver: &'a Solver,
    iterations: u32,
    pct: f64,
    source: &'a str,
    lab: Option<&'a LabRef>,
) -> Finished<'a> {
    Finished {
        solver,
        view: None,
        iterations,
        exploit_pct: pct,
        seconds: 1.5,
        source,
        lab,
    }
}

fn inbox_solved(share: &ShareState) -> Vec<UserExample> {
    files_of(&share.dir.join("inbox"), "ex")
        .iter()
        .map(|p| read_json::<UserExample>(p).unwrap())
        .collect()
}

fn worker() -> Worker {
    Worker {
        queue: Vec::new(),
        seen: HashSet::new(),
        retry_at: Instant::now(),
        retry: RETRY,
        lock_at: Instant::now() - LOCK_EVERY,
        open_since: None,
    }
}

fn inbox_items(share: &ShareState) -> Vec<Item> {
    files_of(&share.dir.join("inbox"), "json")
        .iter()
        .flat_map(|p| read_json::<Vec<Item>>(p).unwrap())
        .collect()
}

/// A solved-looking example of `s` on `board` (numbers made up).
fn example(s: &Situation, board: &str, source: &str) -> UserExample {
    let inputs = s.inputs(board).unwrap();
    let record: ExampleRecord = serde_json::from_value(serde_json::json!({
        "type": "example", "job": inputs.job, "index": inputs.index, "board": inputs.board,
        "pot_type": inputs.pot_type, "pot_bb": inputs.pot_bb, "stack_bb": inputs.stack_bb,
        "rake_pct": inputs.rake_pct, "rake_cap_bb": inputs.rake_cap_bb,
        "range": inputs.range, "reach": [vec![0f32; 169], vec![0f32; 169]],
        "eq": [vec![None::<f32>; 169], vec![None::<f32>; 169]],
        "value": [vec![None::<f32>; 169], vec![None::<f32>; 169]],
        "iterations": 100, "exploit_pct_pot": 0.4, "seconds": 2.0,
    }))
    .unwrap();
    UserExample {
        record,
        menu: Some(datagen::MENU.into()),
        tree: None,
        source: source.into(),
        seats: s.seats.clone(),
        table: s.table.clone(),
    }
}

/// A relay for tests: answers every POST with `code` and `body`, and gives
/// back what it was sent (the request head in lower case, and the body).
fn fake_relay(
    code: u16,
    body: &'static str,
) -> (String, std::sync::mpsc::Receiver<(String, String)>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { break };
            let mut data = Vec::new();
            let mut buf = [0u8; 8192];
            let (head, sent) = loop {
                let n = stream.read(&mut buf).unwrap_or(0);
                data.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&data).to_string();
                if let Some((head, rest)) = text.split_once("\r\n\r\n") {
                    let head = head.to_ascii_lowercase();
                    if head.contains("expect: 100-continue") && rest.is_empty() {
                        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
                    }
                    let want: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length:"))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    if rest.len() >= want {
                        break (head, rest.to_string());
                    }
                }
                if n == 0 {
                    break (String::new(), String::new());
                }
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = tx.send((head, sent));
        }
    });
    (url, rx)
}

#[test]
fn it_is_off_until_switched_on_and_anonymous_until_named() {
    let share = ShareState::at(temp("settings"), "http://127.0.0.1:9".into());
    let s = share.settings();
    assert!(!s.on && s.name.is_empty() && s.key.is_empty());
    assert!(s.postflop && s.reports && s.hands);
    assert!(!s.pool, "nothing is solved a second time unless asked for");
    let st = share.status();
    assert!(!st.on && st.sender.is_empty());

    let on = switched_on(&share);
    assert_eq!(share.settings(), on);
    // no name: the folder is "anon" and a short id of the key, never the key itself
    let sender = on.sender();
    assert!(
        sender.starts_with("anon-") && sender.len() == 5 + 16,
        "{sender}"
    );
    assert!(!sender.contains(&on.key[..8]));
    assert!(datagen::plain_name(&sender));
    let named = Settings {
        name: "River_Rat-7".into(),
        ..on.clone()
    };
    assert_eq!(named.sender(), format!("River_Rat-7-{}", &sender[5..]));

    assert_eq!(clean_name("  Pan  ").unwrap(), "Pan");
    assert_eq!(clean_name("").unwrap(), "");
    assert!(clean_name("two words").is_err());
    assert!(clean_name("../x").is_err());
    assert!(clean_name(&"a".repeat(NAME_MAX + 1)).is_err());

    // two keys are never alike, and a key is 32 hex characters
    let (a, b) = (new_key(), new_key());
    assert_ne!(a, b);
    assert!(a.len() == 32 && a.chars().all(|c| c.is_ascii_hexdigit()));
    let _ = std::fs::remove_dir_all(&share.dir);
}

#[test]
fn only_a_flop_of_a_kept_lab_situation_is_shared() {
    let share = ShareState::at(temp("offer"), "http://127.0.0.1:9".into());
    let s = situation();
    let spot = spot_of(&s, "AsKd7c");
    let flop = [spot.board.clone()];

    // switched off: nothing is kept in line, even for a kept situation
    share.keep(s.clone());
    offer(&share, &spot, &flop, "postflop");
    assert!(inbox_items(&share).is_empty());

    // switched on: still nothing for the solver, until the option to also
    // solve on the pool's bet sizes is ticked
    switched_on(&share);
    offer(&share, &spot, &flop, "postflop");
    assert!(inbox_items(&share).is_empty());
    with_pool(&share);
    offer(&share, &spot, &flop, "postflop");
    let items = inbox_items(&share);
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].board, "AsKd7c");
    assert_eq!(items[0].source, "postflop");
    assert_eq!(items[0].key, format!("{:016x}", s.key()));

    let before = inbox_items(&share).len();
    // a hand added to a range: not what the Lab solved
    let mut w = s.range[0].clone();
    let free = w.iter().position(|&x| x == 0.0).unwrap();
    w[free] = 0.5;
    let mut edited = spot.clone();
    edited.range_oop = datagen::range_text(&w);
    offer(&share, &edited, &flop, "postflop");
    // a hand played a little less often
    let mut w = s.range[1].clone();
    let full = w.iter().position(|&x| x == 1.0).unwrap();
    w[full] = 0.9;
    let mut edited = spot.clone();
    edited.range_ip = datagen::range_text(&w);
    offer(&share, &edited, &flop, "postflop");
    // the two ranges the wrong way round
    let mut edited = spot.clone();
    std::mem::swap(&mut edited.range_oop, &mut edited.range_ip);
    offer(&share, &edited, &flop, "postflop");
    // another pot, another stack
    let mut other = spot.clone();
    other.starting_pot += 1.0;
    offer(&share, &other, &flop, "postflop");
    let mut other = spot.clone();
    other.effective_stack += 5.0;
    offer(&share, &other, &flop, "postflop");
    // a turn or a river board is not a flop
    offer(&share, &spot, &["AsKd7c2h".to_string()], "postflop");
    assert_eq!(inbox_items(&share).len(), before, "none of these is shared");

    // a kind of solve the user unticked
    let mut s2 = share.settings();
    s2.reports = false;
    share.save_settings(&s2).unwrap();
    offer(&share, &spot, &flop, "report");
    assert_eq!(inbox_items(&share).len(), before);
    s2.reports = true;
    share.save_settings(&s2).unwrap();
    offer(
        &share,
        &spot,
        &["AsKd7c".to_string(), "9h8h2c".to_string()],
        "report",
    );
    assert_eq!(inbox_items(&share).len(), before + 2);

    // My Hands: the situation on a random flop, nothing of the hand
    let lab = LabRef {
        range_oop: spot.range_oop.clone(),
        range_ip: spot.range_ip.clone(),
        pot_bb: s.pot_bb,
        stack_bb: s.stack_bb,
    };
    offer_hand(&share, &lab);
    let items = inbox_items(&share);
    let hand = items.iter().find(|i| i.source == "my-hands").unwrap();
    assert!(flop_ok(&hand.board));
    let typed = LabRef {
        pot_bb: 41.0,
        ..lab.clone()
    };
    offer_hand(&share, &typed);
    assert_eq!(
        inbox_items(&share)
            .iter()
            .filter(|i| i.source == "my-hands")
            .count(),
        1
    );

    // another GTOpen program on the same folder finds the situation on disk
    let second = ShareState::at(share.dir.clone(), "http://127.0.0.1:9".into());
    offer(&second, &spot, &["2c2d2h".to_string()], "postflop");
    assert!(inbox_items(&share).iter().any(|i| i.board == "2c2d2h"));
    let _ = std::fs::remove_dir_all(&share.dir);
}

fn flop_ok(board: &str) -> bool {
    solver::cards::parse_cards(board).is_ok_and(|c| c.len() == 3)
}

#[test]
fn the_list_takes_each_flop_of_a_situation_once() {
    let share = ShareState::at(temp("inbox"), "http://127.0.0.1:9".into());
    let s = situation();
    share.keep(s.clone());
    let key = s.key();
    let mut w = worker();
    share.enqueue(key, &["AsKd7c".into(), "9h8h2c".into()], "report");
    // the same flop with its cards in another order, and once more
    share.enqueue(key, &["7cAsKd".into()], "postflop");
    share.enqueue(key, &["AsKd7c".into()], "postflop");
    // a situation nobody kept
    share.enqueue(key ^ 1, &["AsKd7c".into()], "postflop");
    share.take_inbox(&mut w);
    assert_eq!(w.queue.len(), 2);
    assert!(inbox_items(&share).is_empty(), "the inbox is emptied");
    assert_eq!(share.status().waiting, 2);

    // solved and gone from the list, then offered again: not solved twice,
    // by this worker or by one started later
    w.queue.clear();
    share.enqueue(key, &["AsKd7c".into()], "postflop");
    share.take_inbox(&mut w);
    assert!(w.queue.is_empty());
    let mut later = worker();
    later.seen = std::fs::read_to_string(share.dir.join("seen.txt"))
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();
    share.enqueue(key, &["9h8h2c".into(), "2c2d2h".into()], "postflop");
    share.take_inbox(&mut later);
    assert_eq!(later.queue.len(), 1);
    assert_eq!(later.queue[0].board, "2c2d2h");
    let _ = std::fs::remove_dir_all(&share.dir);
}

#[test]
fn a_full_file_is_sealed_sent_and_kept_to_read() {
    let (url, got) = fake_relay(200, r#"{"ok":true}"#);
    let share = ShareState::at(temp("send"), url);
    let settings = switched_on(&share);
    let s = situation();
    let mut w = worker();

    // a few examples wait for more (or for the wait to pass)
    for board in ["AsKd7c", "9h8h2c", "2c2d2h"] {
        share.store(&mut w, &example(&s, board, "report")).unwrap();
    }
    share.seal(&mut w, &settings, false);
    share.seal(&mut w, &settings, true);
    assert_eq!(share.status().ready, 3);
    assert!(
        files_of(&share.dir.join("outbox"), "jsonl").len() == 1,
        "only the open file"
    );

    // waited long enough with nothing more coming: sealed as it is
    w.open_since = Some(Instant::now() - BATCH_WAIT);
    share.seal(&mut w, &settings, true);
    let sealed: Vec<PathBuf> = files_of(&share.dir.join("outbox"), "jsonl");
    assert_eq!(sealed.len(), 1);
    let text = std::fs::read_to_string(&sealed[0]).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 5);
    let header: UserHeader = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(header.format, fmt::USER_FORMAT);
    assert_eq!(header.contributor, settings.sender());
    assert_eq!(header.examples, 3);
    assert_eq!(
        Some(header.batch.as_str()),
        sealed[0].file_stem().and_then(|s| s.to_str())
    );
    assert!(datagen::plain_name(&header.batch));
    let ex: UserExample = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(ex.record.inputs.board, "AsKd7c");
    assert_eq!(lines[4], r#"{"type":"done","examples":3}"#);
    // nothing but the board, the ranges, the game and the results: no name
    // of a player, no hand, no action, no path of this PC
    for word in [
        "hero", "hole", "action", "history", "path", "\\\\", "/home", "C:",
    ] {
        assert!(!text.contains(word), "{word} in a shared file");
    }
    assert_eq!(share.status().ready, 3);

    share.send(&mut w, &settings);
    let (head, body) = got.recv_timeout(Duration::from_secs(20)).unwrap();
    assert!(head.starts_with("post /upload "), "{head}");
    assert!(head.contains("x-gtopen-name: anon"));
    assert!(head.contains(&format!("x-gtopen-key: {}", settings.key)));
    assert!(head.contains(&format!("x-gtopen-batch: {}", header.batch)));
    assert_eq!(body, text, "the file arrives as it was written");
    let st = share.status();
    assert_eq!((st.ready, st.sent_examples, st.sent_files), (0, 3, 1));
    assert!(st.error.is_empty() && st.last_sent > 0);
    let kept = share
        .dir
        .join("sent")
        .join(format!("{}.jsonl", header.batch));
    assert_eq!(std::fs::read_to_string(kept).unwrap(), text);

    // with more flops still to solve the file keeps growing; a batch is
    // sealed as soon as nothing more is waiting
    for i in 0..BATCH + 2 {
        let board = datagen::random_flop(&mut datagen::Rng::new(i as u64 + 5));
        share
            .store(&mut w, &example(&s, &board, "postflop"))
            .unwrap();
    }
    share.seal(&mut w, &settings, false);
    assert_eq!(
        files_of(&share.dir.join("outbox"), "jsonl").len(),
        1,
        "only the open file"
    );
    share.seal(&mut w, &settings, true);
    let out = files_of(&share.dir.join("outbox"), "jsonl");
    assert_eq!(out.len(), 1);
    assert_ne!(out[0].file_name().unwrap(), "current.jsonl");
    assert_eq!(share.status().ready, BATCH + 2);
    // a full file goes out even with more waiting, and what is over stays open
    for i in 0..fmt::MAX_EXAMPLES + 3 {
        let board = datagen::random_flop(&mut datagen::Rng::new(i as u64 + 900));
        share
            .store(&mut w, &example(&s, &board, "my-hands"))
            .unwrap();
    }
    share.seal(&mut w, &settings, false);
    assert_eq!(files_of(&share.dir.join("outbox"), "jsonl").len(), 3);
    let open = std::fs::read_to_string(share.dir.join("outbox").join("current.jsonl")).unwrap();
    assert_eq!(open.lines().count(), 3);
    assert_eq!(share.status().ready, BATCH + 2 + fmt::MAX_EXAMPLES + 3);
    let _ = std::fs::remove_dir_all(&share.dir);
}

#[test]
fn a_failed_send_keeps_the_file_and_a_refused_file_is_set_aside() {
    let s = situation();
    let fill = |share: &ShareState, w: &mut Worker, settings: &Settings| {
        share.store(w, &example(&s, "AsKd7c", "report")).unwrap();
        w.open_since = Some(Instant::now() - BATCH_WAIT);
        share.seal(w, settings, true);
    };

    // nobody answers: kept, said, and not tried again at once
    let share = ShareState::at(temp("down"), "http://127.0.0.1:9".into());
    let settings = switched_on(&share);
    let mut w = worker();
    fill(&share, &mut w, &settings);
    share.send(&mut w, &settings);
    let st = share.status();
    assert_eq!((st.ready, st.sent_files), (1, 0));
    assert!(!st.error.is_empty());
    assert!(w.retry_at > Instant::now() + RETRY / 2);
    assert_eq!(w.retry, RETRY * 2);
    let _ = std::fs::remove_dir_all(&share.dir);

    // the relay is busy: the same, with its own words
    let (url, _got) = fake_relay(429, r#"{"error":"too many files, try again in an hour"}"#);
    let share = ShareState::at(temp("busy"), url);
    let settings = switched_on(&share);
    let mut w = worker();
    fill(&share, &mut w, &settings);
    share.send(&mut w, &settings);
    let st = share.status();
    assert_eq!((st.ready, st.sent_files), (1, 0));
    assert_eq!(st.error, "too many files, try again in an hour");
    let _ = std::fs::remove_dir_all(&share.dir);

    // a page that is not the relay's (its host says it is asleep): not taken
    let (url, _got) = fake_relay(200, "<html>This service is waking up</html>");
    let share = ShareState::at(temp("asleep"), url);
    let settings = switched_on(&share);
    let mut w = worker();
    fill(&share, &mut w, &settings);
    share.send(&mut w, &settings);
    let st = share.status();
    assert_eq!((st.ready, st.sent_files), (1, 0));
    assert!(!st.error.is_empty());
    let _ = std::fs::remove_dir_all(&share.dir);

    // the relay will never take this file: out of the way, not sent again
    let (url, _got) = fake_relay(422, r#"{"error":"line 2: not an example"}"#);
    let share = ShareState::at(temp("refused"), url);
    let settings = switched_on(&share);
    let mut w = worker();
    fill(&share, &mut w, &settings);
    share.send(&mut w, &settings);
    let st = share.status();
    assert_eq!((st.ready, st.sent_files), (0, 0));
    assert_eq!(st.error, "line 2: not an example");
    assert_eq!(files_of(&share.dir.join("refused"), "jsonl").len(), 1);
    assert!(w.retry_at <= Instant::now());
    let _ = std::fs::remove_dir_all(&share.dir);
}

#[test]
fn the_relay_is_found_through_the_published_address() {
    // only a plain https host is an address
    assert_eq!(
        relay_address(r#"{"relay": "https://gtopen-solve-relay.onrender.com/"}"#),
        Ok(Some("https://gtopen-solve-relay.onrender.com".to_string()))
    );
    assert_eq!(relay_address(r#"{"relay": ""}"#), Ok(None)); // paused
    for bad in [
        r#"{"relay": "http://relay.example.com"}"#,
        r#"{"relay": "https://relay.example.com/upload?x=1"}"#,
        r#"{"relay": "https://user:pw@relay.example.com"}"#,
        r#"{"relay": "https://localhost"}"#,
        r#"{"relay": "https://relay.example.com -o x"}"#,
        r#"{"relay": 7}"#,
        r#"{"other": "https://relay.example.com"}"#,
        "<html>not found</html>",
    ] {
        assert!(relay_address(bad).is_err(), "{bad}");
    }

    // the program named outright (tests, a fork) reads no file
    let fixed = ShareState::at(temp("fixed"), "http://127.0.0.1:9/".into());
    assert_eq!(fixed.relay_now().as_deref(), Some("http://127.0.0.1:9"));

    // the app reads the file; a file it cannot read leaves the built-in address
    let dir = temp("address");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("address.json");
    let share = ShareState::published(dir.clone(), file.display().to_string());
    assert_eq!(share.relay_now().as_deref(), Some(RELAY_URL));
    // the file as the repository ships it
    let shipped = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tools/datagen/relay/address.json"
    );
    let share = ShareState::published(dir.clone(), shipped.to_string());
    let found = share.relay_now().expect("the shipped file names a relay");
    assert!(found.starts_with("https://"));
    // a moved relay is followed, and what was read is kept for a while
    std::fs::write(&file, r#"{"relay": "https://relay.example.org"}"#).unwrap();
    let share = ShareState::published(dir.clone(), file.display().to_string());
    assert_eq!(
        share.relay_now().as_deref(),
        Some("https://relay.example.org")
    );
    std::fs::write(&file, r#"{"relay": "https://other.example.org"}"#).unwrap();
    assert_eq!(
        share.relay_now().as_deref(),
        Some("https://relay.example.org")
    );
    // a damaged file keeps the address known so far
    *lock_unpoisoned(&share.address) = Some((
        Instant::now() - Duration::from_secs(1),
        Some("https://relay.example.org".to_string()),
    ));
    std::fs::write(&file, "oops").unwrap();
    assert_eq!(
        share.relay_now().as_deref(),
        Some("https://relay.example.org")
    );

    // a paused relay: the sealed file waits, and the panel says so
    std::fs::write(&file, r#"{"relay": ""}"#).unwrap();
    let share = ShareState::published(dir.clone(), file.display().to_string());
    let settings = switched_on(&share);
    let mut w = worker();
    share
        .store(&mut w, &example(&situation(), "AsKd7c", "report"))
        .unwrap();
    w.open_since = Some(Instant::now() - BATCH_WAIT);
    share.seal(&mut w, &settings, true);
    share.send(&mut w, &settings);
    let st = share.status();
    assert_eq!((st.ready, st.sent_files), (1, 0));
    assert!(st.error.contains("paused"));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&fixed.dir);
}

#[test]
fn only_one_program_works_the_list() {
    let share = ShareState::at(temp("lock"), "http://127.0.0.1:9".into());
    let mut w = worker();
    assert!(share.hold_lock(&mut w));
    assert!(share.hold_lock(&mut w));
    // another program holds a fresh lock
    let path = share.dir.join("worker.lock");
    let other = std::process::id() + 1;
    std::fs::write(
        &path,
        serde_json::json!({"pid": other, "at": now_ms()}).to_string(),
    )
    .unwrap();
    assert!(!share.hold_lock(&mut w));
    // it went away a while ago: the lock is taken over
    std::fs::write(
        &path,
        serde_json::json!({"pid": other, "at": now_ms() - LOCK_FRESH_MS - 1}).to_string(),
    )
    .unwrap();
    assert!(share.hold_lock(&mut w));
    let _ = std::fs::remove_dir_all(&share.dir);
}

#[test]
fn a_shared_solve_ends_when_the_user_wants_the_solver() {
    let inputs = situation().inputs("AsKd7c").unwrap();
    let rounds = std::cell::Cell::new(0);
    let stop = || {
        rounds.set(rounds.get() + 1);
        rounds.get() > 2
    };
    assert!(matches!(pool_solve(&inputs, &stop), Solved::Stopped));
    assert!(rounds.get() <= 4, "it looked {} times", rounds.get());
}

/// A flop on the list waits while Browse compares bet sizes, also when nobody
/// pressed for it.
#[test]
fn a_shared_solve_waits_for_bet_sizes_compared_by_themselves() {
    let app = AppState {
        share: ShareState::at(temp("sizes"), "http://127.0.0.1:9".into()),
        ..Default::default()
    };
    let share = &app.share;
    let s = situation();
    share.keep(s.clone());
    with_pool(share);
    offer(
        share,
        &spot_of(&s, "AsKd7c"),
        &["AsKd7c".to_string()],
        "postflop",
    );
    let mut w = worker();
    *lock_unpoisoned(&share.last_busy) = Instant::now() - QUIET;
    app.resize.pretend_running();
    assert!(!busy(&app), "it makes way itself");
    assert!(!tick(&app, &mut w));
    assert_eq!(w.queue.len(), 1);
    assert!(lock_unpoisoned(&share.last_busy).elapsed() < QUIET);
    let _ = std::fs::remove_dir_all(&share.dir);
}

/// The whole way on the CPU (a minute or more, so not in the usual run):
/// `cargo test --release -p server share -- --ignored --nocapture`. With
/// `GTOPEN_SOLVE_CLI` naming a built solve-cli, the file is also put through
/// the validator's own check.
#[test]
#[ignore]
fn a_kept_situation_is_solved_sealed_and_passes_the_check() {
    let (url, got) = fake_relay(200, r#"{"ok":true}"#);
    let dir = temp("whole");
    let app = AppState {
        share: ShareState::at(dir.clone(), url),
        ..Default::default()
    };
    let share = &app.share;
    let s = situation();
    share.keep(s.clone());
    let boards = ["AsKd7c", "9h8h2c", "QdJd5s"];
    with_pool(share);
    for b in boards {
        offer(share, &spot_of(&s, b), &[b.to_string()], "postflop");
    }
    let mut w = worker();
    *lock_unpoisoned(&share.last_busy) = Instant::now() - QUIET;
    let t0 = Instant::now();
    for _ in 0..boards.len() {
        assert!(tick(&app, &mut w), "a flop is solved per look");
    }
    eprintln!(
        "{} flops in {:.0} s",
        boards.len(),
        t0.elapsed().as_secs_f64()
    );
    assert!(w.queue.is_empty());
    assert_eq!(share.status().ready, boards.len());
    // nothing more is coming and the wait has passed: sealed and sent
    w.open_since = Some(Instant::now() - BATCH_WAIT);
    assert!(!tick(&app, &mut w));
    let (_, body) = got.recv_timeout(Duration::from_secs(30)).unwrap();
    let st = share.status();
    assert_eq!((st.ready, st.sent_examples, st.sent_files), (0, 3, 1));
    for line in body.lines().skip(1).take(boards.len()) {
        let ex: UserExample = serde_json::from_str(line).unwrap();
        assert!(ex.record.exploit_pct_pot <= fmt::TARGET_PCT);
        assert_eq!(fmt::check_tags(&ex), None);
        assert_eq!(ex.check(fmt::USER_FORMAT_VERSION), None);
        assert_eq!(ex.menu.as_deref(), Some(datagen::MENU));
    }
    if let Ok(cli) = std::env::var("GTOPEN_SOLVE_CLI") {
        let sent = files_of(&dir.join("sent"), "jsonl");
        let out = std::process::Command::new(cli)
            .args(["datagen", "verify"])
            .arg(&sent[0])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        eprintln!("{said}{}", String::from_utf8_lossy(&out.stderr));
        assert!(
            out.status.success(),
            "the validator's check refused the file"
        );
        assert!(said.contains("\"kind\": \"user\"") || said.contains("\"kind\":\"user\""));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_finished_solve_is_shared_as_it_is() {
    let share = ShareState::at(temp("own"), "http://127.0.0.1:9".into());
    let s = situation();
    share.keep(s.clone());
    let spot = sized_spot(&s, "As Kd 7c");
    let (solver, iterations, pct) = solved(&spot);
    assert!(pct <= fmt::OWN_MAX_EXPLOIT, "solved to {pct}%");

    // switched off: nothing leaves the solve
    offer_solved(&share, finished(&solver, iterations, pct, "postflop", None));
    assert!(inbox_solved(&share).is_empty());

    switched_on(&share);
    offer_solved(&share, finished(&solver, iterations, pct, "postflop", None));
    assert!(
        inbox_items(&share).is_empty(),
        "nothing waits for a second solve"
    );
    let got = inbox_solved(&share);
    assert_eq!(got.len(), 1);
    let ex = &got[0];
    assert!(ex.own());
    assert_eq!(ex.check(fmt::USER_FORMAT_VERSION), None);
    assert_eq!(fmt::check_tags(ex), None);
    let r = &ex.record;
    // the spot as it was solved: the flop written the one way, the Lab's
    // ranges without tokens, the pot, stack and rake of the spot
    assert_eq!(r.inputs.board, "AsKd7c");
    assert_eq!(r.inputs.range, s.range);
    assert_eq!(
        (
            r.inputs.pot_bb,
            r.inputs.stack_bb,
            r.inputs.rake_pct,
            r.inputs.rake_cap_bb
        ),
        (40.0, 12.0, 0.05, 3.0)
    );
    assert_eq!(
        (r.iterations, r.inputs.pot_type.as_str()),
        (iterations, "3bet")
    );
    assert_eq!(
        (ex.source.as_str(), &ex.seats, &ex.table),
        ("postflop", &s.seats, &s.table)
    );
    // its own bet sizes come with it, so the same tree can be solved again
    let tree = ex.tree.as_ref().unwrap();
    assert_eq!(
        serde_json::to_value(&tree.oop[0]).unwrap(),
        serde_json::json!({"bet": [{"PotPct": 50.0}, {"PotPct": 120.0}], "raise": [{"PrevMult": 2.5}], "donk": []})
    );
    assert_eq!((tree.max_raises, tree.add_allin), (2, false));
    let again = Spot::new(tree.spot_config(&r.inputs)).unwrap();
    assert_eq!(again.tree.nodes.len(), solver.spot.tree.nodes.len());
    assert_eq!(again.weights, solver.spot.weights);
    // the values are the solve's own
    let mine = datagen::extract_values(&solver).unwrap();
    assert_eq!(r.values.value, mine.value);
    assert_eq!(r.values.reach, mine.reach);
    assert!(r.values.value[0].iter().any(|v| v.is_some()));
    // never the number of the situation's example on the pool's bet sizes
    let pool = s.inputs("AsKd7c").unwrap();
    assert_ne!(r.inputs.job, pool.job);
    assert_eq!(r.inputs.index, pool.index);
    assert!((fmt::USER_JOB_BASE..fmt::USER_JOB_BASE + fmt::USER_JOB_SPAN).contains(&r.inputs.job));

    // the worker puts it into the file that is sent, once: the same solve
    // offered again is not sent twice
    let mut w = worker();
    share.take_solved(&mut w);
    assert!(inbox_solved(&share).is_empty());
    assert_eq!((share.status().ready, share.status().waiting), (1, 0));
    offer_solved(&share, finished(&solver, iterations, pct, "report", None));
    share.take_solved(&mut w);
    assert_eq!(share.status().ready, 1);
    let line = std::fs::read_to_string(share.dir.join("outbox").join("current.jsonl")).unwrap();
    for word in ["hero", "hole", "action", "history", "path", "/home", "C:"] {
        assert!(!line.contains(word), "{word} in a shared solve");
    }

    // not shared: a solve that is not accurate, a source the user unticked
    offer_solved(&share, finished(&solver, iterations, 1.3, "postflop", None));
    offer_solved(
        &share,
        finished(&solver, iterations, f64::NAN, "postflop", None),
    );
    offer_solved(&share, finished(&solver, 0, pct, "postflop", None));
    let mut off = share.settings();
    off.reports = false;
    share.save_settings(&off).unwrap();
    offer_solved(&share, finished(&solver, iterations, pct, "report", None));
    off.reports = true;
    share.save_settings(&off).unwrap();
    // a spot whose ranges are not the Lab's: a hand added, another pot
    let mut w2 = s.range[0].clone();
    let free = w2.iter().position(|&x| x == 0.0).unwrap();
    w2[free] = 0.5;
    let mut edited = sized_spot(&s, "9h8h2c");
    edited.range_oop = datagen::range_text(&w2);
    let (other, it2, pct2) = solved(&edited);
    offer_solved(&share, finished(&other, it2, pct2, "postflop", None));
    let mut edited = sized_spot(&s, "9h8h2c");
    edited.starting_pot = 41.0;
    let (other, it2, pct2) = solved(&edited);
    offer_solved(&share, finished(&other, it2, pct2, "postflop", None));
    // a turn spot, and a solve with a lock in it (somebody's play, not the solve)
    let (turn, it3, pct3) = solved(&sized_spot(&s, "AsKd7c2h"));
    offer_solved(&share, finished(&turn, it3, pct3, "postflop", None));
    let (mut locked, it4, pct4) = solved(&sized_spot(&s, "QdJd5s"));
    locked
        .lock_node(&[], solver::LockMode::Freeze, "kept".into())
        .unwrap();
    offer_solved(&share, finished(&locked, it4, pct4, "postflop", None));
    // an all-in up to a share of the pot: the pool's check does not know that size
    let mut limited = sized_spot(&s, "AsKd7c");
    limited.oop[2].bet = "50 a300".into();
    let (own, it5, pct5) = solved(&limited);
    assert!(pct5 <= fmt::OWN_MAX_EXPLOIT, "accurate enough otherwise");
    for source in ["postflop", "report"] {
        offer_solved(&share, finished(&own, it5, pct5, source, None));
    }
    assert!(inbox_solved(&share).is_empty(), "none of these is shared");
    let _ = std::fs::remove_dir_all(&share.dir);
}

/// The pool's own check knows no geometric size: a solve with one stays on
/// this computer, however good it is.
#[test]
fn a_solve_with_a_geometric_size_is_not_shared() {
    let share = ShareState::at(temp("own-geometric"), "http://127.0.0.1:9".into());
    let s = situation();
    share.keep(s.clone());
    switched_on(&share);
    let shared = |spot: &SpotRequest| {
        let (solver, iterations, pct) = solved(spot);
        assert!(pct <= fmt::OWN_MAX_EXPLOIT, "solved to {pct}%");
        for source in ["postflop", "report"] {
            offer_solved(&share, finished(&solver, iterations, pct, source, None));
        }
        inbox_solved(&share).len()
    };
    let plain = sized_spot(&s, "AsKd7c");
    let mut geometric = plain.clone();
    geometric.ip[1].bet = "50 e".into();
    assert_eq!(shared(&geometric), 0);
    // the same spot without it is
    assert_eq!(shared(&plain), 2);
    let _ = std::fs::remove_dir_all(&share.dir);
}

#[test]
fn my_hands_shares_the_solve_of_the_flop_that_was_played() {
    let share = ShareState::at(temp("own-hands"), "http://127.0.0.1:9".into());
    let s = situation();
    share.keep(s.clone());
    switched_on(&share);
    let lab_spot = spot_of(&s, "AsKd7c");
    let lab = LabRef {
        range_oop: lab_spot.range_oop.clone(),
        range_ip: lab_spot.range_ip.clone(),
        pot_bb: s.pot_bb,
        stack_bb: s.stack_bb,
    };
    // the hand's flop: the Lab's two ranges, the pot and stacks of the hand
    let mut played = sized_spot(&s, "Td9d4c");
    played.starting_pot = 37.5;
    played.effective_stack = 14.0;
    let (solver, iterations, pct) = solved(&played);
    offer_solved(
        &share,
        finished(&solver, iterations, pct, "my-hands", Some(&lab)),
    );
    let got = inbox_solved(&share);
    assert_eq!(got.len(), 1);
    let r = &got[0].record;
    assert_eq!(got[0].source, "my-hands");
    assert_eq!(
        (r.inputs.board.as_str(), r.inputs.pot_bb, r.inputs.stack_bb),
        ("Td9d4c", 37.5, 14.0)
    );
    assert_eq!(r.inputs.range, s.range);
    assert_eq!(r.inputs.pot_type, "3bet");
    assert!(
        inbox_items(&share).is_empty(),
        "no random flop waits for the solver"
    );

    // My Hands unticked, an export the Lab never made, and a hand whose
    // cards had to be added to a range: none of them is shared
    let before = inbox_solved(&share).len();
    let mut off = share.settings();
    off.hands = false;
    share.save_settings(&off).unwrap();
    offer_solved(
        &share,
        finished(&solver, iterations, pct, "my-hands", Some(&lab)),
    );
    off.hands = true;
    share.save_settings(&off).unwrap();
    let typed = LabRef {
        pot_bb: 41.0,
        ..lab.clone()
    };
    offer_solved(
        &share,
        finished(&solver, iterations, pct, "my-hands", Some(&typed)),
    );
    let mut added = sized_spot(&s, "Td9d4c");
    added.range_oop = format!("{},7h2c:0.05", added.range_oop);
    let (other, it2, pct2) = solved(&added);
    offer_solved(&share, finished(&other, it2, pct2, "my-hands", Some(&lab)));
    assert_eq!(inbox_solved(&share).len(), before);
    let _ = std::fs::remove_dir_all(&share.dir);
}

#[test]
fn unticking_the_pool_option_forgets_what_was_waiting() {
    let share = ShareState::at(temp("pool-off"), "http://127.0.0.1:9".into());
    let s = situation();
    share.keep(s.clone());
    with_pool(&share);
    let mut w = worker();
    share.enqueue(s.key(), &["AsKd7c".into(), "9h8h2c".into()], "report");
    share.take_inbox(&mut w);
    assert_eq!((w.queue.len(), share.status().waiting), (2, 2));
    // a solve that was sent stays known
    share.mark_seen(&mut w, "700000000001 5");
    share.drop_queue(&mut w);
    assert!(w.queue.is_empty());
    assert_eq!(share.status().waiting, 0);
    let seen = std::fs::read_to_string(share.dir.join("seen.txt")).unwrap();
    assert_eq!(seen.trim(), "700000000001 5");
    // ticked again later, the same flops can be listed again
    share.enqueue(s.key(), &["AsKd7c".into()], "report");
    share.take_inbox(&mut w);
    assert_eq!(w.queue.len(), 1);
    let _ = std::fs::remove_dir_all(&share.dir);
}

#[test]
fn a_relay_is_asked_whether_it_reads_this_builds_files() {
    assert!(relay_reads(
        r#"{"ok": true, "formats": [1, 2], "what": "x"}"#
    ));
    // the relay as it was before own solves, a page of the host, nothing
    assert!(!relay_reads(
        r#"{"ok": true, "what": "GTOpen solve relay"}"#
    ));
    assert!(!relay_reads(r#"{"ok": true, "formats": [1]}"#));
    assert!(!relay_reads("<html>waking up</html>"));
    assert!(!relay_reads(""));

    // the published relay is asked before a file goes: one that does not
    // read version 2 yet leaves the file waiting, never refused for good
    let dir = temp("reads");
    let s = situation();
    for (health, sent) in [
        (r#"{"ok":true}"#, false),
        (r#"{"ok":true,"formats":[1,2]}"#, true),
    ] {
        let (url, got) = fake_relay(200, health);
        let address = dir.join("address.json");
        std::fs::write(&address, format!(r#"{{"relay": "{url}"}}"#)).unwrap();
        let share = ShareState {
            // a local test relay is plain http, which the published file may not name
            address: Mutex::new(Some((Instant::now() + ADDRESS_EVERY, Some(url.clone())))),
            ..ShareState::published(
                dir.join(if sent { "b" } else { "a" }),
                address.display().to_string(),
            )
        };
        let settings = switched_on(&share);
        let mut w = worker();
        share
            .store(&mut w, &example(&s, "AsKd7c", "report"))
            .unwrap();
        w.open_since = Some(Instant::now() - BATCH_WAIT);
        share.seal(&mut w, &settings, true);
        share.send(&mut w, &settings);
        let (head, _) = got.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(head.starts_with("get /health "), "{head}");
        if sent {
            let (head, _) = got.recv_timeout(Duration::from_secs(20)).unwrap();
            assert!(head.starts_with("post /upload "), "{head}");
            // (the fake relay's answer to the upload is not a taken file)
        } else {
            assert!(got.recv_timeout(Duration::from_millis(300)).is_err());
            let st = share.status();
            assert_eq!((st.ready, st.sent_files), (1, 0));
            assert!(st.error.contains("not ready yet"), "{}", st.error);
            assert!(files_of(&share.dir.join("refused"), "jsonl").is_empty());
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_example_kept_by_an_older_build_gets_its_menu_named() {
    let s = situation();
    let mut old = example(&s, "AsKd7c", "report");
    old.menu = None;
    let line = serde_json::to_string(&old).unwrap();
    let named: UserExample = serde_json::from_str(&named_menu(&line)).unwrap();
    assert_eq!(named.menu.as_deref(), Some(datagen::MENU));
    assert_eq!(named.check(fmt::USER_FORMAT_VERSION), None);
    assert_eq!(named.record.inputs, old.record.inputs);
    let new = serde_json::to_string(&example(&s, "AsKd7c", "report")).unwrap();
    assert_eq!(named_menu(&new), new);
}

/// An own solve the whole way (a few seconds of solving): with
/// `GTOPEN_SOLVE_CLI` naming a built solve-cli, the sealed file is put
/// through the validator's own check, which solves the stored bet sizes
/// again. `cargo test --release -p server share -- --ignored --nocapture`.
#[test]
#[ignore]
fn an_own_solve_is_sealed_and_passes_the_check() {
    let (url, got) = fake_relay(200, r#"{"ok":true}"#);
    let dir = temp("own-whole");
    let app = AppState {
        share: ShareState::at(dir.clone(), url),
        ..Default::default()
    };
    let share = &app.share;
    switched_on(share);
    let s = situation();
    share.keep(s.clone());
    let boards = ["AsKd7c", "9h8h2c", "QdJd5s", "Td9d4c"];
    for b in boards {
        let (solver, iterations, pct) = solved(&sized_spot(&s, b));
        offer_solved(share, finished(&solver, iterations, pct, "report", None));
    }
    let mut w = worker();
    assert!(!tick(&app, &mut w), "nothing is solved by the worker");
    assert_eq!(
        (share.status().ready, share.status().waiting),
        (boards.len(), 0)
    );
    w.open_since = Some(Instant::now() - BATCH_WAIT);
    tick(&app, &mut w);
    let (_, body) = got.recv_timeout(Duration::from_secs(30)).unwrap();
    assert_eq!(body.lines().count(), boards.len() + 2);
    let header: UserHeader = serde_json::from_str(body.lines().next().unwrap()).unwrap();
    assert_eq!(header.format_version, 2);
    assert_eq!(header.check(), None);
    if let Ok(cli) = std::env::var("GTOPEN_SOLVE_CLI") {
        let sent = files_of(&dir.join("sent"), "jsonl");
        let out = std::process::Command::new(&cli)
            .args(["datagen", "verify"])
            .arg(&sent[0])
            .args(["--sample", "4"])
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        eprintln!("{said}{}", String::from_utf8_lossy(&out.stderr));
        assert!(
            out.status.success(),
            "the validator's check refused the file"
        );
        assert!(said.contains("\"own\":4"), "{said}");
        // a value changed by hand is found by the re-solve
        let text = std::fs::read_to_string(&sent[0]).unwrap();
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        for line in lines.iter_mut().skip(1).take(boards.len()) {
            let mut ex: UserExample = serde_json::from_str(line).unwrap();
            for v in ex.record.values.value[0].iter_mut().flatten() {
                *v = (*v + 0.3).min(1.0);
            }
            *line = serde_json::to_string(&ex).unwrap();
        }
        let forged = dir.join("forged.jsonl");
        std::fs::write(&forged, lines.join("\n") + "\n").unwrap();
        let out = std::process::Command::new(&cli)
            .args(["datagen", "verify"])
            .arg(&forged)
            .args(["--sample", "2"])
            .output()
            .unwrap();
        assert!(!out.status.success(), "changed values passed the check");
        assert!(String::from_utf8_lossy(&out.stdout).contains("re-solve differs"));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file sealed before the public name changed goes out under the name of now,
/// in its first line as in the request: the relay would refuse it for good
/// otherwise, and a name that was taken back is not published any more.
#[test]
fn a_waiting_file_goes_out_under_the_name_of_now() {
    let s = situation();
    for (before, now) in [
        ("alice", ""),
        ("", "alice-v2"),
        ("alice", "bob"),
        ("al", "al"),
    ] {
        let (url, got) = fake_relay(200, r#"{"ok":true}"#);
        let share = ShareState::at(temp(&format!("rename-{before}-{now}")), url);
        let mut settings = switched_on(&share);
        settings.name = before.to_string();
        share.save_settings(&settings).unwrap();
        let mut w = worker();
        share
            .store(&mut w, &example(&s, "AsKd7c", "report"))
            .unwrap();
        w.open_since = Some(Instant::now() - BATCH_WAIT);
        share.seal(&mut w, &settings, true);
        let sealed = std::fs::read_to_string(&files_of(&share.dir.join("outbox"), "jsonl")[0]);
        let sealed = sealed.unwrap();

        settings.name = now.into();
        share.save_settings(&settings).unwrap();
        share.send(&mut w, &settings);

        let (head, body) = got.recv_timeout(Duration::from_secs(20)).unwrap();
        let name = if now.is_empty() { "anon" } else { now };
        assert!(
            head.contains(&format!("x-gtopen-name: {name}\r\n")),
            "{head}"
        );
        let (first, rest) = body.split_once('\n').unwrap();
        let header: UserHeader = serde_json::from_str(first).unwrap();
        assert_eq!(header.contributor, settings.sender());
        assert!(header.contributor.starts_with(&format!("{name}-")));
        // nothing else of the file changed
        let (was, solves) = sealed.split_once('\n').unwrap();
        assert_eq!(rest, solves);
        let mut was: UserHeader = serde_json::from_str(was).unwrap();
        was.contributor = header.contributor.clone();
        assert_eq!(serde_json::to_string(&was).unwrap(), first);
        assert_eq!(share.status().sent_files, 1);
        assert!(files_of(&share.dir.join("refused"), "jsonl").is_empty());
        let _ = std::fs::remove_dir_all(&share.dir);
    }
}

#[test]
fn write_atomic_avoids_same_pid_temp_collisions() {
    let dir = temp("atomic");
    std::fs::create_dir_all(&dir).unwrap();
    std::thread::scope(|sc| {
        for t in 0..8usize {
            let path = dir.join(format!("shared.ext{t}"));
            sc.spawn(move || {
                for i in 0..20usize {
                    write_atomic(&path, &format!("t{t}-{i}")).unwrap();
                }
            });
        }
    });
    for t in 0..8usize {
        assert_eq!(
            std::fs::read_to_string(dir.join(format!("shared.ext{t}"))).unwrap(),
            format!("t{t}-19")
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn sent_file_rejects_windows_reserved_names() {
    let dir = temp("sent-reserved");
    let app = Arc::new(AppState {
        share: ShareState::at(dir.clone(), "http://127.0.0.1:9".into()),
        ..Default::default()
    });
    for bad in [
        "CON", "con", "PRN", "AUX", "NUL", "COM1", "COM9", "LPT1", "LPT9", "CON.test",
    ] {
        let err = sent_file(State(app.clone()), Query(SentQuery { name: bad.into() }))
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST, "{bad}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn stand_down_with_concurrent_busy_does_not_deadlock() {
    let dir = temp("deadlock");
    let app = Arc::new(AppState {
        share: ShareState::at(dir.clone(), "http://127.0.0.1:9".into()),
        ..Default::default()
    });

    // Install a tiny river postflop session.
    let pf_cfg: SpotConfig = serde_json::from_str(
        r#"{
            "board": "Ks9h5d3c2s",
            "range_oop": "AA",
            "range_ip": "KK",
            "tree": {
                "starting_pot": 10.0,
                "effective_stack": 20.0,
                "oop": [{},{},{"bet":[{"PotPct":50.0}]}],
                "ip": [{},{},{"bet":[{"PotPct":50.0}]}]
            }
        }"#,
    )
    .unwrap();
    install_session(
        &app,
        Session {
            solver: Arc::new(Mutex::new(Solver::new(Arc::new(
                Spot::new(pf_cfg).unwrap(),
            )))),
            stop: Arc::new(AtomicBool::new(false)),
            worker: None,
            lock_gen: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        },
        StatusInfo {
            state: "ready".into(),
            ..Default::default()
        },
    );

    // Install a tiny 2-seat preflop session.
    let lab_cfg: solver::preflop::PreflopConfig = serde_json::from_value(serde_json::json!({
        "positions": ["SB", "BB"],
        "posts": [0.5, 1.0],
        "stack": 10.0,
        "open_raises": [2.5],
        "raise_mults": [],
        "max_raises": 1,
        "realization": "raw"
    }))
    .unwrap();
    let lab_solver = solver::preflop::PreflopSolver::new(lab_cfg, preflop_equity()).unwrap();
    pf_install_session(
        &app,
        PreflopSession {
            solver: Arc::new(Mutex::new(lab_solver)),
            stop: Arc::new(AtomicBool::new(false)),
            abandon: Arc::new(AtomicBool::new(false)),
            status: Arc::new(Mutex::new(PreflopStatus {
                state: "idle".into(),
                ..Default::default()
            })),
            worker: None,
        },
        None,
    )
    .await
    .unwrap();

    // Emulates `share::tick` actively holding `on_solver = true` while polling
    // `busy(&app)` (which acquires app.status, app.report, app.preflop,
    // app.hands.status, app.why.progress, MW.status).
    let spawn_fake_pool = |app: &Arc<AppState>| {
        app.share.stop.store(false, Ordering::SeqCst);
        app.share.on_solver.store(true, Ordering::SeqCst);
        let app2 = app.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_secs(5) {
                if busy(&app2) && app2.share.stop.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            app2.share.on_solver.store(false, Ordering::SeqCst);
        })
    };

    // 1) Postflop start_solve
    let pool = spawn_fake_pool(&app);
    let t0 = Instant::now();
    let solve_req: SolveRequest = serde_json::from_value(serde_json::json!({
        "max_iterations": 1, "target_exploit_pct": 100.0
    }))
    .unwrap();
    let _ = start_solve(State(app.clone()), Json(solve_req))
        .await
        .unwrap();
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "start_solve deadlocked on stand_down: {:?}",
        t0.elapsed()
    );
    assert!(!app.share.on_solver.load(Ordering::SeqCst));
    pool.join().unwrap();
    stop_current(&app, true);

    // 2) Preflop pf_solve
    let pool = spawn_fake_pool(&app);
    let t0 = Instant::now();
    let pf_req: PfSolveRequest = serde_json::from_value(serde_json::json!({
        "iterations": 1, "target_gap": 100.0
    }))
    .unwrap();
    let _ = pf_solve(State(app.clone()), Json(pf_req)).await.unwrap();
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "pf_solve deadlocked on stand_down: {:?}",
        t0.elapsed()
    );
    assert!(!app.share.on_solver.load(Ordering::SeqCst));
    pool.join().unwrap();
    pf_stop_and_join(&app, None).await.unwrap();

    // 3) My Hands hands::run
    let pool = spawn_fake_pool(&app);
    let hands_name = format!("pr7_deadlock_{}", std::process::id());
    let hands_req: hands::RunRequest = serde_json::from_value(serde_json::json!({
        "name": hands_name,
        "max_iterations": 1,
        "target": 100.0,
        "jobs": [{
            "id": "h1",
            "hero": 0,
            "combo": "AsAd",
            "steps": [],
            "spot": {
                "board": "AhKs2d",
                "range_oop": "AA",
                "range_ip": "KK",
                "starting_pot": 10.0,
                "effective_stack": 20.0,
                "oop": [{"bet":"","raise":"","donk":""},{"bet":"","raise":"","donk":""},{"bet":"","raise":"","donk":""}],
                "ip": [{"bet":"","raise":"","donk":""},{"bet":"","raise":"","donk":""},{"bet":"","raise":"","donk":""}]
            }
        }]
    }))
    .unwrap();
    let t0 = Instant::now();
    let _ = hands::run(State(app.clone()), Json(hands_req))
        .await
        .unwrap();
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "hands::run deadlocked on stand_down: {:?}",
        t0.elapsed()
    );
    assert!(!app.share.on_solver.load(Ordering::SeqCst));
    pool.join().unwrap();
    let _ = hands::stop(State(app.clone())).await;
    let wait = Instant::now();
    while app.hands.running() && wait.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = std::fs::remove_file(format!("saves/hands/{hands_name}.flops.json"));
    let _ = std::fs::remove_dir_all(&dir);
}
