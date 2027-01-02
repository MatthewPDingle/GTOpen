//! The text interface for scripts (`upi.rs`, docs/upi.md): sessions in memory
//! against the engine itself, and the real `solve-cli upi` over pipes.
//!
//! What can hang if it is broken runs under a watchdog, so that a deadlock
//! fails a test instead of stopping them all.

use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, ExitStatus, Stdio},
    sync::{mpsc, Arc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use solver::{
    cards::{card_to_string, combo_index, NUM_COMBOS},
    icm::postflop::PostflopIcm,
    query::HandView,
    seven_deuce::SevenDeucePrize,
    tree::{parse_sizes, StreetSizing, TreeConfig},
    upi::{commands, UpiOptions, UpiSession},
    LockMode, NodeView, PathStep, Range, Solver, Spot, SpotConfig, Storage,
};

const PATIENCE: Duration = Duration::from_secs(90);

/// A turn on which diamonds and spades are alike and both players have choices
/// to make, solved in no time. Without an accuracy a solve does exactly the
/// iterations it is told to.
const SPOT: &str = "\
set_board Th 9h 2c 4c
set_pot 0 0 20
set_eff_stack 60
set_range OOP AA,KK:0.5,QJs,T9s,76s
set_range IP JJ,TT,AQs,AJs,KJs
set_bet_sizes OOP turn bet 50%
set_bet_sizes OOP turn raise 60%
set_bet_sizes IP turn bet 50% a
set_bet_sizes IP turn raise 60%
set_bet_sizes OOP river bet 75%
set_bet_sizes OOP river donk 33%
set_bet_sizes IP river bet 75%
set_accuracy 0
build_tree";

/// `SPOT` for the engine.
fn config() -> SpotConfig {
    let street = |bet: &str, raise: &str, donk: &str| StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: parse_sizes(donk).unwrap(),
    };
    SpotConfig {
        board: "Th9h2c4c".to_string(),
        range_oop: "AA,KK:0.5,QJs,T9s,76s".to_string(),
        range_ip: "JJ,TT,AQs,AJs,KJs".to_string(),
        tree: TreeConfig {
            starting_pot: 20.0,
            effective_stack: 60.0,
            oop: [
                StreetSizing::default(),
                street("50", "60", ""),
                street("75", "", "33"),
            ],
            ip: [
                StreetSizing::default(),
                street("50 a", "60", ""),
                street("75", "", ""),
            ],
            ..Default::default()
        },
    }
}

fn engine(storage: Storage, rounds: u32) -> Solver {
    let mut solver = Solver::with_storage(Arc::new(Spot::new(config()).unwrap()), storage);
    solve_on(&mut solver, rounds);
    solver
}

fn solve_on(solver: &mut Solver, rounds: u32) {
    for _ in 0..rounds {
        solver.iterate();
    }
    solver.ensure_symmetric();
}

/// `0 1 9d`: the first action, the second, then the 9d.
fn path(steps: &str) -> Vec<PathStep> {
    (steps.split_whitespace())
        .map(|step| match step.parse() {
            Ok(index) => PathStep::Action { index },
            Err(_) => PathStep::Card {
                card: step.to_string(),
            },
        })
        .collect()
}

/// A session in memory.
struct Chat(UpiSession);

impl Chat {
    fn new() -> Chat {
        Chat(UpiSession::new(UpiOptions::default()))
    }

    fn with_tree() -> Chat {
        let mut chat = Chat::new();
        chat.all(SPOT);
        chat
    }

    /// The lines of a reply, without its end.
    fn ask(&mut self, line: &str) -> Vec<String> {
        let mut out = Vec::new();
        self.0.execute(line, &mut out).unwrap();
        let text = String::from_utf8(out).unwrap();
        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
        assert_eq!(lines.pop().as_deref(), Some("END"), "{line}: {text}");
        lines
    }

    fn ok(&mut self, line: &str) -> Vec<String> {
        let reply = self.ask(line);
        let failed = reply.iter().any(|l| l.starts_with("ERROR"));
        assert!(!failed, "{line}: {reply:?}");
        reply
    }

    fn all(&mut self, script: &str) {
        for line in script.lines() {
            self.ok(line);
        }
    }

    fn error(&mut self, line: &str) -> String {
        let reply = self.ask(line);
        let [only] = &reply[..] else {
            panic!("{line}: not one line but {reply:?}");
        };
        let reason = only.strip_prefix("ERROR: ");
        reason.unwrap_or_else(|| panic!("{line}: {only}")).into()
    }

    /// The number a reply gives as `key: number`.
    fn number(&mut self, line: &str, key: &str) -> f64 {
        number(&self.ok(line), key)
    }

    /// The setting `show_metadata` shows for a command.
    fn setting(&mut self, command: &str) -> String {
        let shown = self.ok("show_metadata");
        let of = |line: &String| Some(line.strip_prefix(command)?.trim().to_string());
        shown.iter().find_map(of).unwrap_or_default()
    }

    fn rows(&mut self, line: &str) -> Vec<Vec<f32>> {
        let reply = self.ok(line);
        let row = |line: &String| line.split(' ').map(|x| x.parse().unwrap()).collect();
        reply.iter().map(row).collect()
    }
}

fn number(reply: &[String], key: &str) -> f64 {
    (reply.iter())
        .find_map(|line| line.strip_prefix(key)?.strip_prefix(": ")?.parse().ok())
        .unwrap_or_else(|| panic!("no {key} in {reply:?}"))
}

/// Run a test that a deadlock would keep from ending.
fn watched(test: impl FnOnce() + Send + 'static) {
    let (done, wait) = mpsc::channel();
    let test = std::thread::spawn(move || {
        test();
        done.send(()).ok();
    });
    if wait.recv_timeout(PATIENCE) == Err(mpsc::RecvTimeoutError::Timeout) {
        panic!("no end after {PATIENCE:?}: a deadlock?");
    }
    if let Err(panic) = test.join() {
        std::panic::resume_unwind(panic);
    }
}

/// A fresh folder for files.
fn folder(name: &str) -> PathBuf {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let id = std::process::id();
    let dir = std::env::temp_dir().join(format!("gtopen-upi-{name}-{id}-{}", now.as_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `row` must hold exactly what `value` says of player `p`'s hands in `view`,
/// and `none` for every other combo.
fn assert_row(
    row: &[f32],
    view: &NodeView,
    p: usize,
    none: f32,
    what: &str,
    value: impl Fn(&HandView) -> f32,
) {
    let mut want = vec![none; NUM_COMBOS];
    for hand in &view.players[p].hands {
        let on_board = |c| view.board.contains(&card_to_string(c));
        if !on_board(hand.c1) && !on_board(hand.c2) {
            want[combo_index(hand.c1, hand.c2)] = value(hand);
        }
    }
    assert_eq!(row.len(), NUM_COMBOS, "{what}");
    for (i, (got, want)) in row.iter().zip(&want).enumerate() {
        let same = got == want || (got.is_nan() && want.is_nan());
        assert!(same, "{what}, combo {i}: {got}, not {want}");
    }
}

/// Everything a script can read at a node must be what the engine says of it.
/// `nodes`: the id, the same for `path`, the kind of node and its chips.
fn assert_reads(chat: &mut Chat, engine: &Solver, nodes: &[(&str, &str, &str, &str)]) {
    for &(id, steps, kind, chips) in nodes {
        let view = engine.node_view(&path(steps)).unwrap();
        let cards = view.available_cards.as_ref();
        let children = cards.map_or(view.actions.len(), Vec::len);
        let node = chat.ok(&format!("show_node {id}"));
        let expected = [
            id.to_string(),
            kind.to_string(),
            view.board.join(" "),
            chips.to_string(),
            format!("{children} children"),
            "flags:".to_string(),
        ];
        assert_eq!(node, expected);
        let family = chat.ok(&format!("show_children {id}"));
        assert_eq!(family.len(), 7 * children, "{id}");
        for (i, child) in family.chunks(7).enumerate() {
            let label = match cards {
                Some(cards) => &cards[i],
                None => &view.actions[i].label,
            };
            assert_eq!(child[0], format!("child {i}: {label}"));
            assert_eq!(child[1..], chat.ok(&format!("show_node {}", child[1])));
        }
        for (p, who) in ["OOP", "IP"].into_iter().enumerate() {
            let reach = chat.rows(&format!("show_range {who} {id}"));
            assert_row(&reach[0], &view, p, 0.0, id, |h| h.reach);
            let ev = chat.rows(&format!("calc_ev {who} {id}"));
            assert_eq!((reach.len(), ev.len()), (1, 3));
            assert_row(&ev[0], &view, p, f32::NAN, id, |h| h.ev.unwrap_or(f32::NAN));
            assert_row(&ev[1], &view, p, 0.0, id, |h| h.valid);
            assert_row(&ev[2], &view, p, f32::NAN, id, |h| h.eq.unwrap_or(f32::NAN));
        }
        let Some(p) = view.player else {
            let why = chat.error(&format!("show_strategy {id}"));
            assert_eq!(why, format!("nobody acts at {id}"));
            continue;
        };
        let play = chat.rows(&format!("show_strategy {id}"));
        assert_eq!(play.len(), children);
        for (a, row) in play.iter().enumerate() {
            let share = |h: &HandView| h.strategy.as_ref().unwrap()[a];
            assert_row(row, &view, p as usize, 0.0, id, share);
        }
    }
}

fn root_evs(root: &NodeView) -> [f64; 2] {
    [0, 1].map(|p| {
        let (mut sum, mut mass) = (0f64, 0f64);
        for hand in &root.players[p].hands {
            let weight = hand.reach as f64 * hand.valid as f64;
            sum += hand.ev.unwrap_or(0.0) as f64 * weight;
            mass += weight;
        }
        sum / mass
    })
}

/// The two EVs and the gap of the whole spot, worked out from the engine.
fn assert_results(chat: &mut Chat, engine: &Solver) {
    let results = chat.ok("calc_results");
    let root = engine.node_view(&[]).unwrap();
    let [oop, ip] = root_evs(&root);
    assert_eq!(number(&results, "OOP EV"), oop);
    assert_eq!(number(&results, "IP EV"), ip);
    assert!((oop + ip - root.pot).abs() < 1e-4);
    let gap = engine.exploitability();
    assert_eq!(number(&results, "exploit_chips"), gap);
    assert_eq!(number(&results, "exploit_pct"), gap / root.pot * 100.0);
    assert_eq!(number(&results, "iteration"), engine.iteration as f64);
}

#[test]
fn a_script_reads_what_the_engine_answers() {
    watched(|| {
        for (name, storage) in [("i16", Storage::Compressed), ("f32", Storage::F32)] {
            let engine = engine(storage, 40);
            let mut chat = Chat::new();
            chat.ok(&format!("set_storage {name}"));
            chat.all(SPOT);
            assert_eq!(chat.ok("go 40"), ["go ok!"]);
            let end = chat.ok("wait_for_solver");
            assert_eq!(number(&end, "iteration"), 40.0);
            assert_eq!(number(&end, "exploit_chips"), engine.exploitability());
            assert_eq!(end.last().unwrap(), "wait_for_solver ok!");
            assert_results(&mut chat, &engine);
            // of the 9d and the 9s, as of the Ad and the As, the solver has
            // only seen one
            assert_reads(
                &mut chat,
                &engine,
                &[
                    ("r:0", "", "OOP_DEC", "0 0 20"),
                    ("r:0:c", "0", "IP_DEC", "0 0 20"),
                    ("r:0:c:b10", "0 1", "OOP_DEC", "0 10 20"),
                    ("r:0:c:b10:b34", "0 1 2", "IP_DEC", "34 10 20"),
                    ("r:0:b10:c", "1 1", "SPLIT_NODE", "10 10 20"),
                    ("r:0:b10:f", "1 0", "END_NODE", "10 0 20"),
                    ("r:0:c:b10:c:9d", "0 1 1 9d", "OOP_DEC", "10 10 20"),
                    ("r:0:c:b10:c:9s", "0 1 1 9s", "OOP_DEC", "10 10 20"),
                    ("r:0:c:c:Ad:b15", "0 0 Ad 1", "IP_DEC", "15 0 20"),
                    ("r:0:c:c:As:b15", "0 0 As 1", "IP_DEC", "15 0 20"),
                    ("r:0:c:b60:c:3d", "0 2 1 3d", "END_NODE", "60 60 20"),
                ],
            );
        }
    });
}

#[test]
fn the_ev_of_an_action_is_that_of_its_child_less_its_price() {
    let mut chat = Chat::with_tree();
    chat.ok("solve_sync 100");
    for (who, id, children) in [
        ("OOP", "r:0", &[("r:0:c", 0.0), ("r:0:b10", 10.0)][..]),
        (
            "IP",
            "r:0:c",
            &[("r:0:c:c", 0.0), ("r:0:c:b10", 10.0), ("r:0:c:b60", 60.0)],
        ),
        (
            "OOP",
            "r:0:c:b10",
            &[
                ("r:0:c:b10:f", 0.0),
                ("r:0:c:b10:c", 10.0),
                ("r:0:c:b10:b34", 34.0),
            ],
        ),
        // 10 of the 34 are in already
        (
            "IP",
            "r:0:c:b10:b34",
            &[
                ("r:0:c:b10:b34:f", 0.0),
                ("r:0:c:b10:b34:c", 24.0),
                ("r:0:c:b10:b34:b60", 50.0),
            ],
        ),
    ] {
        let mut ev = |id: &str| chat.rows(&format!("calc_ev {who} {id}")).remove(0);
        let whole = ev(id);
        let parts: Vec<(Vec<f32>, f32)> = children.iter().map(|c| (ev(c.0), c.1)).collect();
        let play = chat.rows(&format!("show_strategy {id}"));
        assert_eq!(play.len(), parts.len(), "{id}");
        let mut seen = 0;
        for i in (0..NUM_COMBOS).filter(|i| whole[*i].is_finite()) {
            let sum: f32 = (play.iter().zip(&parts))
                .map(|(row, (ev, price))| row[i] * (ev[i] - price))
                .sum();
            assert!(
                (sum - whole[i]).abs() < 1e-3,
                "{id}, combo {i}: {sum}, not {}",
                whole[i]
            );
            seen += 1;
        }
        assert!(seen > 10, "{id}: {seen} hands");
    }
}

#[test]
fn a_flop_is_read_down_to_the_river() {
    watched(|| {
        // clubs and hearts are alike until one of them comes
        let bet = |sizes: &str| StreetSizing {
            bet: parse_sizes(sizes).unwrap(),
            ..Default::default()
        };
        let sizes = || [bet("50"), bet("50"), bet("50")];
        let config = SpotConfig {
            board: "Ks7s2d".to_string(),
            range_oop: "AA,AKs,87s".to_string(),
            range_ip: "QQ,KQs,A7s:0.3".to_string(),
            tree: TreeConfig {
                starting_pot: 5.5,
                effective_stack: 20.0,
                rake_pct: 0.0,
                oop: sizes(),
                ip: sizes(),
                ..Default::default()
            },
        };
        let mut engine =
            Solver::with_storage(Arc::new(Spot::new(config).unwrap()), Storage::Compressed);
        solve_on(&mut engine, 12);

        let mut chat = Chat::new();
        for line in [
            "set_board Ks7s2d",
            "set_pot 5.5",
            "set_eff_stack 20",
            "set_accuracy 0",
        ] {
            chat.ok(line);
        }
        chat.ok("set_range OOP AA,AKs,87s");
        chat.ok("set_range IP QQ,KQs,A7s:0.3");
        for who in ["OOP", "IP"] {
            for street in ["flop", "turn", "river"] {
                chat.ok(&format!("set_bet_sizes {who} {street} bet 50%"));
            }
        }
        chat.ok("build_tree");
        chat.ok("solve_sync 12");
        assert_results(&mut chat, &engine);
        assert_reads(
            &mut chat,
            &engine,
            &[
                ("r:0:c:b2.75", "0 1", "OOP_DEC", "0 2.75 5.5"),
                ("r:0:c:c:9h", "0 0 9h", "OOP_DEC", "0 0 5.5"),
                (
                    "r:0:c:b2.75:c:Ah:c:c",
                    "0 1 1 Ah 0 0",
                    "SPLIT_NODE",
                    "2.75 2.75 5.5",
                ),
                ("r:0:c:c:9h:c:c:4c", "0 0 9h 0 0 4c", "OOP_DEC", "0 0 5.5"),
                (
                    "r:0:c:c:9c:c:c:4h:b2.75",
                    "0 0 9c 0 0 4h 1",
                    "IP_DEC",
                    "2.75 0 5.5",
                ),
                (
                    "r:0:c:c:7h:c:c:7c:c:c",
                    "0 0 7h 0 0 7c 0 0",
                    "END_NODE",
                    "0 0 5.5",
                ),
            ],
        );
    });
}

#[test]
fn rows_follow_show_hand_order() {
    let mut chat = Chat::new();
    let order = chat.ok("show_hand_order");
    let order: Vec<&str> = order[0].split(' ').collect();
    assert_eq!(order.len(), NUM_COMBOS);
    let start = [
        "2d2c", "2h2c", "2h2d", "2s2c", "2s2d", "2s2h", "3c2c", "3c2d", "3c2h", "3c2s", "3d2c",
        "3d2d", "3d2h", "3d2s", "3d3c", "3h2c",
    ];
    assert_eq!(order[..16], start);
    assert_eq!(order[1323..], ["AsAc", "AsAd", "AsAh"]);

    // each name stands where the range that holds only it has its weight
    for (i, name) in order.iter().enumerate() {
        assert_eq!(Range::parse(name).unwrap().weights[i], 1.0, "{name}");
    }
    chat.all(SPOT);
    let reach = chat.rows("show_range OOP r:0").remove(0);
    let at = |name: &str| reach[order.iter().position(|n| *n == name).unwrap()];
    assert_eq!(
        [at("AsAh"), at("KdKc"), at("7s6s"), at("Td9d")],
        [1.0, 0.5, 1.0, 1.0]
    );
    assert_eq!(
        [at("Th9h"), at("QsQh")],
        [0.0, 0.0],
        "on the board, not in the range"
    );
}

#[test]
fn a_range_may_be_text_or_1326_weights() {
    let mut chat = Chat::new();
    chat.all(SPOT);
    // the same range as text, in quotes, and as the weights of the text
    let list = |range: &Range| {
        let words: Vec<String> = range.weights.iter().map(f32::to_string).collect();
        words.join(" ")
    };
    let oop = Range::parse("AA,KK:0.5,QJs,T9s,76s").unwrap();
    let text = chat.rows("show_range OOP r:0");
    for range in ["\"AA, KK:0.5 QJs;T9s 76s\"".to_string(), list(&oop)] {
        chat.ok(&format!("set_range oop {range}"));
        chat.ok("build_tree");
        assert_eq!(chat.rows("show_range OOP r:0"), text, "{range}");
    }
    assert_eq!(chat.setting("set_range OOP"), "AA,KK:0.5,QJs,T9s,76s");

    // weights no text has room for come through to the last bit
    let mut odd = Range::default();
    for (i, w) in odd.weights.iter_mut().enumerate() {
        *w = 1.0 / (3.0 + i as f32);
    }
    chat.ok(&format!("set_range OOP {}", list(&odd)));
    chat.ok("build_tree");
    let reach = chat.rows("show_range OOP r:0").remove(0);
    let board = Range::parse("Th9h,Th2c,Th4c,9h2c,9h4c,4c2c").unwrap();
    let mut left = 0;
    for (i, (got, want)) in reach.iter().zip(&odd.weights).enumerate() {
        assert!(*got == *want || *got == 0.0, "combo {i}: {got}, not {want}");
        assert!(board.weights[i] == 0.0 || *got == 0.0);
        left += (*got > 0.0) as usize;
    }
    assert_eq!(left, 48 * 47 / 2, "every combo the board leaves");

    for (wrong, why) in [
        ("0 1 0.5", "expected 1326 weights, got 3"),
        (&"0 ".repeat(1326), "the range has no hands"),
        (
            &"2 ".repeat(1326),
            "a weight is a number from 0 to 1, not 2",
        ),
        (
            &"nan ".repeat(1326),
            "a weight is a number from 0 to 1, not NaN",
        ),
        ("AA:0", "the range has no hands"),
        ("", "the range has no hands"),
        ("AA,Zz", "invalid range token: \"Zz\""),
    ] {
        assert_eq!(chat.error(&format!("set_range IP {wrong}")), why);
    }
    // numbers that name pairs are text
    chat.ok("set_range IP 99 88 77");
    assert_eq!(chat.setting("set_range IP"), "99 88 77");
}

#[test]
fn settings_are_read_in_every_form_they_come_in() {
    let mut chat = Chat::new();
    for (line, setting, shown) in [
        ("set_board Ks 7s 2d", "set_board", "Ks7s2d"),
        ("set_board ks7S2d", "set_board", "Ks7s2d"),
        ("set_board Ks,7s,2d,Ah,As", "set_board", "Ks7s2dAhAs"),
        ("set_pot 60", "set_pot", "60"),
        ("set_pot 0 0 5.5", "set_pot", "5.5"),
        ("set_pot 10 10 40", "set_pot", "60"),
        ("set_pot 5 10 45.5", "set_pot", "60.5"),
        ("set_pot 2.3 2.3 1.1", "set_pot", "5.7"),
        ("SET_EFF_STACK 97.5", "set_eff_stack", "97.5"),
        (
            "set_bet_sizes OOP flop bet 33% 75 a",
            "set_bet_sizes OOP flop bet",
            "33 75 a",
        ),
        (
            "set_bet_sizes ip river raise 2.5x,60%,allin",
            "set_bet_sizes IP river raise",
            "2.5x 60 a",
        ),
        (
            "set_bet_sizes OOP turn donk 33.5%",
            "set_bet_sizes OOP turn donk",
            "33.5",
        ),
        (
            "set_bet_sizes OOP turn donk none",
            "set_bet_sizes OOP turn donk",
            "",
        ),
        ("set_max_raises 0", "set_max_raises", "0"),
        ("set_allin_threshold 67%", "set_allin_threshold", "0.67"),
        ("set_allin_threshold 67", "set_allin_threshold", "0.67"),
        ("set_allin_threshold 1", "set_allin_threshold", "1"),
        ("set_rake 5 3", "set_rake", "0.05 3"),
        ("set_rake 5% 3", "set_rake", "0.05 3"),
        ("set_rake 0.05 3", "set_rake", "0.05 3"),
        ("set_rake 0.5% 0", "set_rake", "0.005 0"),
        ("set_accuracy 0.5%", "set_accuracy", "0.5%"),
        ("set_accuracy 0.5 %", "set_accuracy", "0.5%"),
        ("set_accuracy 0.5", "set_accuracy", "0.5 chips"),
        ("set_accuracy 0.5 chips", "set_accuracy", "0.5 chips"),
        ("set_algorithm CFR+", "set_algorithm", "cfr+"),
        ("set_algorithm pcfr+", "set_algorithm", "pcfr+"),
        ("set_storage f32", "set_storage", "f32"),
        ("set_storage compressed", "set_storage", "i16"),
        ("set_threads 2", "set_threads", "2"),
        ("set_threads 0", "set_threads", ""),
    ] {
        chat.ok(line);
        assert_eq!(chat.setting(setting), shown, "{line}");
    }
    // where a number can mean two things, the reply says which it was
    let echo = |chat: &mut Chat, line: &str| chat.ok(line).join("|");
    assert_eq!(
        echo(&mut chat, "set_accuracy 0.3"),
        "accuracy_chips: 0.3|set_accuracy ok!"
    );
    assert_eq!(
        echo(&mut chat, "set_accuracy 0.3%"),
        "accuracy_pct: 0.3|set_accuracy ok!"
    );
    assert_eq!(echo(&mut chat, "set_pot 5 10 45"), "pot: 60|set_pot ok!");
    assert_eq!(
        echo(&mut chat, "set_rake 0.07 0"),
        "rake_pct: 7|rake_cap: none|set_rake ok!"
    );
    assert_eq!(
        echo(&mut chat, "set_allin_threshold 0.9"),
        "allin_threshold_pct: 90|set_allin_threshold ok!"
    );
}

#[test]
fn show_metadata_can_be_played_back() {
    let mut chat = Chat::with_tree();
    chat.ok("set_rake 4.5% 3");
    chat.ok("set_max_raises 2");
    chat.ok("set_accuracy 0.07 chips");
    let nodes = chat.number("build_tree", "nodes");
    let shown = chat.ok("show_metadata");
    let mut twin = Chat::new();
    twin.all_but_comments(&shown);
    assert_eq!(twin.number("build_tree", "nodes"), nodes);
    assert_eq!(twin.ok("show_metadata"), shown);
    // every kind of bet size comes back as it was typed
    for (street, kind, sizes) in [
        ("flop", "bet", "33 e a300"),
        ("turn", "bet", "2e e150 a"),
        ("river", "raise", "2.5x 3e87.5 60"),
    ] {
        let line = format!("set_bet_sizes OOP {street} {kind} {sizes}");
        chat.ok(&line);
        assert!(chat.ok("show_metadata").contains(&line), "{line}");
    }
}

impl Chat {
    fn all_but_comments(&mut self, lines: &[String]) {
        for line in lines.iter().filter(|l| !l.starts_with('#')) {
            self.ok(line);
        }
    }

    fn children(&mut self, id: &str) -> Vec<String> {
        self.ok(&format!("show_children {id}"))
            .chunks(7)
            .map(|child| child[1].clone())
            .collect()
    }
}

const BY_LINE: &str = "\
set_board Th9h2c4c
set_pot 20
set_eff_stack 60
set_range OOP AA,KK:0.5,QJs,T9s,76s
set_range IP JJ,TT,AQs,AJs,KJs
set_storage f32
set_accuracy 0
add_line 10 10 20 60
add_line 10 33 60
add_line 0 7 28 28 55
add_line 0 0 0 13 40
add_line 0 60";

#[test]
fn a_line_can_end_at_any_decision_and_bets_count_from_the_root() {
    let mut chat = Chat::new();
    chat.all("set_board Ks7s2d\nset_pot 60\nset_eff_stack 100\nset_range OOP AA\nset_range IP KK");
    chat.all("add_line 30 30 75 75\nadd_line 0 0 30 30\nadd_line 30 80 100\nbuild_tree");
    assert_eq!(chat.children("r:0"), ["r:0:c", "r:0:b30"]);
    assert_eq!(
        chat.children("r:0:b30"),
        ["r:0:b30:f", "r:0:b30:c", "r:0:b30:b80"]
    );
    assert_eq!(chat.ok("show_node r:0:b30:c:3c:b75")[3], "75 30 60");
    assert_eq!(chat.ok("show_node r:0:b30:c:3c:b75:c:4h")[1], "END_NODE");
    assert_eq!(chat.ok("show_node r:0:c:c:3c:b30:c:4h")[3], "30 30 60");
    assert_eq!(
        chat.ok("show_node r:0:b30:b80:b100:c:3c:4h")[3],
        "100 100 60"
    );
    assert_eq!(chat.ok("show_node r:0:b30:c:3c:c:c:4h")[1], "END_NODE");
    chat.all("clear_lines\nset_board Ks7s2d3c4h\nadd_line 0 92.5\nbuild_tree");
    assert_eq!(chat.children("r:0"), ["r:0:c"]);
    assert_eq!(chat.children("r:0:c"), ["r:0:c:c", "r:0:c:b92.5"]);
    assert_eq!(chat.ok("show_node r:0:c:b92.5:c")[3], "92.5 92.5 60");
}

#[test]
fn lines_change_only_the_named_branch_of_a_size_menu() {
    let mut chat = Chat::new();
    chat.all(BY_LINE);
    chat.all("clear_lines\nset_board Th9h2c4c5d\nset_bet_sizes OOP river bet 50 75 a\nset_bet_sizes IP river raise 2x");
    let size = chat.ok("build_tree");
    let root = chat.ok("show_children r:0");
    chat.all("remove_line 10 20\nremove_line 15\nremove_line 14 28\nadd_line 10 20 40\nadd_line 12.5\nadd_line 10 37.5\nadd_line 57");
    assert_eq!(chat.ok("show_children r:0"), root);
    chat.ok("build_tree");
    assert_eq!(
        chat.children("r:0"),
        ["r:0:c", "r:0:b10", "r:0:b12.5", "r:0:b57", "r:0:b60"]
    );
    assert_eq!(
        chat.children("r:0:b10"),
        ["r:0:b10:f", "r:0:b10:c", "r:0:b10:b37.5"]
    );
    assert_eq!(chat.children("r:0:b12.5")[2], "r:0:b12.5:b25");
    assert_eq!(chat.children("r:0:b57")[2], "r:0:b57:b60");
    assert_eq!(chat.ok("clear_lines"), ["clear_lines ok!"]);
    assert_eq!(chat.ok("build_tree"), size);
    assert_eq!(chat.ok("show_children r:0"), root);
}

#[test]
fn close_bets_have_separate_ids_and_locks() {
    let mut chat = Chat::new();
    chat.all(
        "set_board 2c3d4h5d7s\nset_pot 100\nset_eff_stack 300\nset_range OOP AA\nset_range IP KK",
    );
    chat.all("add_line 10.0000115 40\nadd_line 10.0000125 60\nadd_line -0 20\nbuild_tree");
    assert!(chat
        .ok("show_metadata")
        .contains(&"add_line 0 20".to_string()));
    let (a, b) = ("r:0:b10.0000115", "r:0:b10.0000125");
    assert_eq!(chat.children("r:0"), ["r:0:c", a, b]);
    assert_eq!(chat.children(a)[2], format!("{a}:b40"));
    assert_eq!(chat.children(b)[2], format!("{b}:b60"));
    chat.ok(&format!("lock_node {b}"));
    assert_eq!(chat.ok("show_node r:0:a1")[5], "flags:");
    assert_eq!(chat.ok("show_node r:0:a2")[5], "flags: locked");
}

#[test]
fn bad_lines_leave_the_settings_and_solve_alone() {
    let mut chat = Chat::new();
    chat.all(BY_LINE);
    chat.all("build_tree\nsolve_sync 2\nlock_node r:0:b10");
    let results = chat.ok("calc_results");
    let settings = chat.ok("show_metadata");
    for bad in [
        "add_line",
        "remove_line",
        "clear_lines now",
        "add_line NaN",
        "add_line 1 -inf",
        "add_line Inf",
        "remove_line -1",
        "add_line 0 30 junk",
        "add_line 10 9",
        "add_line 10 19",
        "add_line 10 30 49",
        "remove_line 30 10",
        "remove_line 0",
        "remove_line 10 10",
        "add_line 60.01",
        "add_line 60 60 60",
        "add_line 0 0 0 0 1",
        "remove_line 0 0 0 0 1",
        "add_line 1e-12",
        "add_line 59.9999999",
        &format!("add_line {}", "0 ".repeat(65)),
    ] {
        let why = chat.error(bad);
        assert!(
            !why.is_empty() && !why.contains("internal error"),
            "{bad}: {why}"
        );
    }
    assert_eq!(chat.ok("show_metadata"), settings);
    for (change, undo, why) in [
        ("set_eff_stack 50", "set_eff_stack 60", "effective stack"),
        (
            "set_eff_stack 12345678901.23456",
            "set_eff_stack 60",
            "too large",
        ),
        ("set_pot 1e50", "set_pot 20", "too large"),
        ("set_board Th9h2c4c5d", "set_board Th9h2c4c", "river"),
        ("set_max_raises 0", "set_max_raises 10", "raises"),
    ] {
        chat.ok(change);
        assert!(chat.error("build_tree").contains(why));
        assert_eq!(chat.ok("calc_results"), results);
        assert_eq!(chat.ok("show_node r:0:b10")[5], "flags: locked");
        chat.ok(undo);
        assert_eq!(chat.ok("show_metadata"), settings);
    }
    chat.ok("set_players 3");
    let three = chat.ok("show_metadata");
    for bad in ["add_line 10", "remove_line 10"] {
        assert!(chat.error(bad).contains("two players only"));
        assert_eq!(chat.ok("show_metadata"), three);
    }
    chat.ok("set_players 2");
    assert!(chat.setting("add_line").is_empty());
    assert_eq!(chat.ok("calc_results"), results);
    let mut early = Chat::new();
    early.all("add_line 20 30\nset_board Ks7s2d3c4h\nset_pot 60\nset_range OOP AA\nset_range IP KK\nset_eff_stack 40");
    assert!(early.error("build_tree").contains("raise to at least 40"));
    early.all("set_eff_stack 30\nbuild_tree");
    early.all("set_pot 100\nbuild_tree");
    assert_eq!(early.ok("show_node r:0:b20:b30:c")[3], "30 30 100");
}

#[test]
fn a_line_is_kept_for_a_warm_start_a_size_comparison_and_why() {
    use solver::tree::{Action, TreeLines};

    let mut cfg = config();
    cfg.tree.oop = Default::default();
    cfg.tree.ip = Default::default();
    cfg.tree
        .set_lines(&TreeLines {
            add_lines: vec![vec![10.0, 10.0, 20.0, 60.0], vec![0.0, 10.0, 10.0, 30.0]],
            ..Default::default()
        })
        .unwrap();
    let spot = Arc::new(Spot::new(cfg).unwrap());
    let mut s = Solver::new(Arc::clone(&spot));
    solve_on(&mut s, 12);
    let river = path("1 1 9d");
    let why = s
        .bet_reasons(&river, Some(0), Some(1), &s.story_groups(1))
        .unwrap();
    assert!(why.river && why.replies.len() == 3);
    let hand = why.hands.iter().find(|h| h.gain.is_some()).unwrap();
    assert!((hand.gain.unwrap() - hand.parts.unwrap().iter().sum::<f32>()).abs() < 1e-4);
    let branch = s.branch_at(&river).unwrap();
    let sub = branch.spot(None, None).unwrap();
    assert_eq!(sub.tree.actions[..2], [Action::Check, Action::Bet(10.0)]);
    assert!(sub.tree.actions.contains(&Action::Raise(50.0)));
    let mut warm = Solver::new(spot);
    let carried = warm
        .warm_start(&s.into_warm_source(), solver::warm::WARM_CLOCK)
        .unwrap();
    assert_eq!(carried.share, 1.0);
    solve_on(&mut warm, 2);
    assert!(warm.exploitability().is_finite());
}

#[test]
fn lines_survive_both_saves_and_replaying_the_settings() {
    watched(|| {
        let mut chat = Chat::new();
        chat.all(BY_LINE);
        chat.all("set_bet_sizes OOP turn bet 50 a\nremove_line 60");
        let built = chat.ok("build_tree");
        let menu = |c: &mut Chat| {
            ["r:0", "r:0:b10", "r:0:b10:c:9d", "r:0:c:b7:b28:c:9s"]
                .map(|id| c.ok(&format!("show_children {id}")))
        };
        let before = menu(&mut chat);
        chat.ok("solve_sync 150");
        let solved = chat.ok("calc_results");
        assert!(number(&solved, "exploit_pct") < 0.1, "{solved:?}");
        assert!((number(&solved, "OOP EV") + number(&solved, "IP EV") - 20.0).abs() < 1e-4);
        chat.ok("lock_node r:0:b10");
        chat.ok("set_strategy r:0:b10:c:9s 0.25 0.75");
        chat.ok("solve_sync 10");
        let play = chat.ok("show_strategy r:0:b10:c:9d");
        let locked = chat.ok("calc_results");
        let metadata = chat.ok("show_metadata");
        assert!(metadata.contains(&"remove_line 60".to_string()));
        assert!(metadata.contains(&"add_line 0 7 28 28 55".to_string()));
        let dir = folder("lines");
        for kind in ["full", "small"] {
            let file = dir.join(format!("{kind}.gto"));
            let file = file.to_str().unwrap();
            chat.ok(&format!("dump_tree \"{file}\" {kind}"));
            let expected_magic = if kind == "small" {
                b"GTOSOLVEY\n"
            } else {
                b"GTOSOLVE7\n"
            };
            assert!(
                std::fs::read(file).unwrap().starts_with(expected_magic),
                "{kind} save must carry line magic"
            );
            let mut loaded = Chat::new();
            loaded.all("add_line 50\nset_accuracy 0\nset_storage f32");
            let info = loaded.ok(&format!("load_tree \"{file}\""));
            assert_eq!(number(&info, "nodes"), number(&built, "nodes"));
            assert_eq!(loaded.ok("show_metadata"), metadata);
            assert_eq!(loaded.ok("show_node r:0:b10")[5], "flags: locked");
            assert_eq!(loaded.ok("show_strategy r:0:b10:c:9d"), play);
            let read = loaded.ok("calc_results");
            for key in ["OOP EV", "IP EV", "exploit_chips"] {
                let tol = if kind == "small" { 0.02 } else { 0.0 };
                assert!(
                    (number(&read, key) - number(&locked, key)).abs() <= tol,
                    "{kind}: {read:?}"
                );
            }
            let mut replay = Chat::with_tree();
            replay.all("add_line 3\nremove_line 10");
            replay.all_but_comments(&loaded.ok("show_metadata"));
            for c in [&mut replay, &mut loaded] {
                assert_eq!(c.ok("build_tree"), built);
                assert_eq!(menu(c), before);
                c.ok("solve_sync 150");
                assert_eq!(c.ok("calc_results"), solved);
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    });
}

#[test]
fn a_node_can_be_named_in_several_ways() {
    let mut chat = Chat::with_tree();
    for (long, short) in [
        ("r:0", "r"),
        ("r:0:c", "r:0:a0"),
        ("r:0:c", "R:0:C"),
        ("r:0:c", "r:c"),
        ("r:0:b10", "r:0:a1"),
        ("r:0:b10", "r:0:b10.004"),
        ("r:0:b10", "r:0:b10.000"),
        ("r:0:c:b60", "r:0:c:a2"),
        ("r:0:b10:f", "r:0:b10:a0"),
        ("r:0:b10:c", "r:0:b10:a1"),
        ("r:0:b10:c:9d", "r:0:b10:c:c9d"),
        ("r:0:b10:c:9d", "r:0:a1:a1:9D"),
        // 10 on the turn and 30 on the river make 40
        ("r:0:b10:c:9d:b40", "r:0:b10:c:9d:a1"),
    ] {
        let node = chat.ok(&format!("show_node {short}"));
        assert_eq!(node[0], long, "{short}");
        assert_eq!(node, chat.ok(&format!("show_node {long}")));
    }
    let river = chat.ok("show_node r:0:c:b10:c:9d");
    assert_eq!(
        river[4], "2 children",
        "OOP leads into IP's bet with 33% only"
    );
    assert_eq!(
        chat.ok("show_node r:0:c:b10:c:9d:a1")[0],
        "r:0:c:b10:c:9d:b23.2"
    );
}

#[test]
fn a_solve_can_be_stopped_at_once() {
    watched(|| {
        let mut chat = Chat::with_tree();
        for _ in 0..20 {
            assert_eq!(chat.ok("go"), ["go ok!"]);
            let end = chat.ok("stop");
            assert_eq!(end.last().unwrap(), "stop ok!");
            assert!(number(&end, "exploit_pct").is_finite());
        }
        // what is there after a stop is a whole solve that goes on
        let before = chat.number("calc_results", "iteration");
        assert_eq!(chat.number("solve_sync 10", "iteration"), before + 10.0);
        // the round it stopped at is as good as the same round without a stop
        let same = engine(Storage::Compressed, before as u32 + 10);
        assert_eq!(chat.number("stop", "exploit_chips"), same.exploitability());
    });
}

#[test]
fn nothing_touches_a_tree_that_is_being_solved() {
    watched(|| {
        let mut chat = Chat::with_tree();
        chat.ok("go");
        let answered = [
            "is_ready",
            "set_end_string END",
            "show_version",
            "show_metadata",
            "show_hand_order",
        ];
        let ends = ["stop", "wait_for_solver", "exit", "quit"];
        for (name, _) in commands() {
            if answered
                .iter()
                .any(|line| line.split(' ').next() == Some(name))
            {
                continue;
            }
            if !ends.contains(&name) {
                let why = "solver is running; call stop or wait_for_solver first";
                assert_eq!(chat.error(&format!("{name} r:0")), why, "{name}");
            }
        }
        for line in answered {
            chat.ok(line);
        }
        assert!(chat.ok("show_metadata").contains(&"# solving".to_string()));
        // no accuracy and no limit: waiting would take for ever
        assert!(chat.error("wait_for_solver").ends_with("call stop"));
        std::thread::sleep(Duration::from_millis(25));
        assert!(chat.number("stop", "iteration") > 0.0);
        assert!(chat
            .error("solve_sync")
            .starts_with("nothing would end this solve"));
        chat.ok("show_node r:0");
    });
}

#[test]
fn a_solve_ends_at_its_accuracy_or_its_limit() {
    watched(|| {
        let mut chat = Chat::with_tree();
        // so many more iterations each time
        assert_eq!(chat.number("solve_sync 7", "iteration"), 7.0);
        assert_eq!(chat.number("solve_sync 5 steps", "iteration"), 12.0);
        chat.ok("go 3 iterations");
        // the tree comes back by itself once the solve is over
        let start = Instant::now();
        while chat.ask("show_node r:0")[0].starts_with("ERROR") {
            assert!(start.elapsed() < PATIENCE);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(chat.number("wait_for_solver", "iteration"), 15.0);
        assert_eq!(chat.number("wait_for_solver", "iteration"), 15.0, "again");
        assert!(chat.number("solve_sync 0.05 seconds", "iteration") > 15.0);

        chat.ok("set_accuracy 1%");
        let end = chat.ok("solve_sync");
        assert!(number(&end, "exploit_pct") <= 1.0, "{end:?}");
        chat.ok("set_accuracy 0.05 chips");
        let end = chat.ok("solve_sync");
        assert!(number(&end, "exploit_chips") <= 0.05, "{end:?}");
        let same = engine(Storage::Compressed, number(&end, "iteration") as u32);
        assert_eq!(number(&end, "exploit_chips"), same.exploitability());
        // an accuracy out of reach does not keep a limit from ending it
        chat.ok("set_accuracy 0.0000001%");
        let before = number(&end, "iteration");
        assert_eq!(chat.number("solve_sync 25", "iteration"), before + 25.0);
    });
}

#[test]
fn threads_and_algorithm_are_the_scripts_choice() {
    watched(|| {
        // one thread must do: the solve and whoever waits for it are not in
        // each other's way, and the numbers are the same
        let mut chat = Chat::with_tree();
        chat.ok("solve_sync 25");
        let usual = chat.ok("calc_results");
        let mut chat = Chat::new();
        chat.ok("set_threads 1");
        chat.all(SPOT);
        chat.ok("go 25");
        chat.ok("wait_for_solver");
        assert_eq!(chat.ok("calc_results"), usual);
        chat.ok("set_threads 3");
        assert_eq!(chat.ok("calc_results"), usual);
        // more than the processor has are not taken
        let most = std::thread::available_parallelism().unwrap().get();
        assert_eq!(chat.number("set_threads 1", "threads"), 1.0);
        assert_eq!(chat.number("set_threads 100000", "threads"), most as f64);
        assert_eq!(chat.setting("set_threads"), most.to_string());
        let own = rayon::current_num_threads();
        assert_eq!(chat.number("set_threads 0", "threads"), own as f64);
        assert_eq!(chat.setting("set_threads"), "");

        for name in ["cfr+", "pcfr+"] {
            let mut chat = Chat::with_tree();
            chat.ok(&format!("set_algorithm {name}"));
            let mut engine = engine(Storage::Compressed, 0);
            engine.algo = solver::Algorithm::parse(name).unwrap();
            solve_on(&mut engine, 25);
            let gap = chat.number("solve_sync 25", "exploit_chips");
            assert_eq!(gap, engine.exploitability(), "{name}");
        }
    });
}

#[test]
fn a_lock_holds_and_the_other_player_answers_it() {
    watched(|| {
        let mut chat = Chat::with_tree();
        chat.ok("solve_sync 200");
        let free = chat.number("calc_results", "OOP EV");
        // the engine does the same
        let mut engine = engine(Storage::Compressed, 200);
        let before = engine.action_shares(&[], &[]).unwrap().1[1];
        let at = path("1");
        let freqs = vec![0.9, 0.1, 0.0];
        (engine.lock_node(&at, LockMode::Range { freqs }, "x".into())).unwrap();

        // IP is to give up nine times in ten when OOP bets
        let said = chat.ok("lock_node r:0:b10 0.9 0.1 0");
        assert_eq!(said.last().unwrap(), "lock_node ok!");
        let shares: Vec<f64> = (said[0].strip_prefix("frequencies: ").unwrap())
            .split(' ')
            .map(|x| x.parse().unwrap())
            .collect();
        // hands that never fold stay in, and the reply does not hide it
        let reached = engine.action_shares(&at, &[]).unwrap().1;
        for (said, reached) in shares.iter().zip(&reached) {
            assert!((said - reached).abs() < 1e-6, "{shares:?}, {reached:?}");
        }
        assert!(
            shares[0] > 0.5 && shares[0] < 0.89 && shares[2] == 0.0,
            "{shares:?}"
        );
        assert_eq!(chat.ok("show_node r:0:b10")[5], "flags: locked");
        assert_eq!(chat.ok("show_children r:0")[7 + 6], "flags: locked");
        assert_eq!(chat.ok("show_node r:0")[5], "flags:");
        let locked = chat.rows("show_strategy r:0:b10");
        // how far this is from the end is measured again, not remembered
        let gap = engine.exploitability();
        assert_eq!(chat.number("calc_results", "exploit_chips"), gap);

        // the clock starts again at 20, as it does in the app
        engine.restart_after_locks(200);
        solve_on(&mut engine, 200);
        assert_eq!(chat.number("solve_sync 200", "iteration"), 220.0);
        let results = chat.ok("calc_results");
        assert_eq!(number(&results, "exploit_chips"), engine.exploitability());
        assert_eq!(chat.rows("show_strategy r:0:b10"), locked, "it holds");
        assert!(
            number(&results, "OOP EV") > free + 0.5,
            "{free}, then {results:?}"
        );
        // OOP bet about half the hands and now bets them all
        let bets = engine.action_shares(&[], &[]).unwrap().1[1];
        assert!(
            before > 0.3 && before < 0.7 && bets > 0.95,
            "{before}, then {bets}"
        );

        assert_eq!(
            chat.ok("unlock_node r:0:b10"),
            ["removed: 1", "unlock_node ok!"]
        );
        assert_eq!(
            chat.ok("unlock_node r:0:b10"),
            ["removed: 0", "unlock_node ok!"]
        );
        assert_eq!(chat.ok("show_node r:0:b10")[5], "flags:");
        chat.ok("solve_sync 400");
        let back = chat.number("calc_results", "OOP EV");
        assert!((back - free).abs() < 0.1, "{free} became {back}");

        // as it plays now, also under a card the solver never dealt
        let play = chat.rows("show_strategy r:0:c:c:9s");
        chat.ok("lock_node r:0:c:c:9s");
        chat.ok("lock_node r:0:c:c:9s"); // twice is once
        assert_eq!(chat.ok("show_node r:0:c:c:9s")[5], "flags: locked");
        assert_eq!(
            chat.ok("show_node r:0:c:c:9d")[5],
            "flags: locked",
            "its mirror"
        );
        assert_eq!(chat.ok("show_node r:0:c:c:9c")[5], "flags:");
        let locked = chat.rows("show_strategy r:0:c:c:9s");
        for (x, y) in play.iter().flatten().zip(locked.iter().flatten()) {
            // the play under a mirror card is a copy, rounded to 16 bits again
            assert!((x - y).abs() < 1e-4, "{x} became {y}");
        }
        chat.ok("lock_node r:0 1 0");
        chat.ok("solve_sync 50");
        assert_eq!(chat.rows("show_strategy r:0:c:c:9s"), locked, "it holds");
        assert_eq!(chat.ok("clear_locks"), ["removed: 2", "clear_locks ok!"]);
        assert_eq!(chat.ok("show_node r:0:c:c:9s")[5], "flags:");

        for (line, why) in [
            ("lock_node r:0:b10:c", "only action nodes can be locked"),
            ("lock_node r:0 1", "expected 2 action frequencies, got 1"),
            (
                "lock_node r:0 0 0",
                "at least one frequency must be positive",
            ),
            ("lock_node r:0 -1 2", "frequencies must be finite and >= 0"),
            ("lock_node r:0 a b", "\"a\" is not a number"),
        ] {
            assert_eq!(chat.error(line), why, "{line}");
        }
        assert_eq!(
            chat.ok("clear_locks")[0],
            "removed: 0",
            "errors lock nothing"
        );
    });
}

#[test]
fn a_strategy_can_be_set_hand_by_hand() {
    watched(|| {
        let mut chat = Chat::with_tree();
        chat.ok("solve_sync 60");
        let order = chat.ok("show_hand_order").remove(0);
        let order: Vec<&str> = order.split(' ').collect();
        let line = |id: &str, rows: &[Vec<f32>]| {
            let words: Vec<String> = rows.iter().flatten().map(f32::to_string).collect();
            format!("set_strategy {id} {}", words.join(" "))
        };

        // rows that came out go back in, also under a card
        for id in ["r:0", "r:0:c:b10", "r:0:c:c:9s"] {
            let play = chat.rows(&format!("show_strategy {id}"));
            chat.ok(&line(id, &play));
            let after = chat.rows(&format!("show_strategy {id}"));
            for (x, y) in play.iter().flatten().zip(after.iter().flatten()) {
                assert!((x - y).abs() < 1e-3, "{id}: {x} became {y}");
            }
            assert_eq!(chat.ok(&format!("show_node {id}"))[5], "flags: locked");
        }
        // and rows a script made up: aces check, the rest bets
        let aces = |i: usize| order[i].matches('A').count() == 2;
        let check: Vec<f32> = (0..NUM_COMBOS).map(|i| aces(i) as u8 as f32).collect();
        let bet: Vec<f32> = check.iter().map(|x| 1.0 - x).collect();
        chat.ok(&line("r:0", &[check.clone(), bet]));
        let play = chat.rows("show_strategy r:0");
        let reach = chat.rows("show_range OOP r:0").remove(0);
        for i in (0..NUM_COMBOS).filter(|i| reach[*i] > 0.0) {
            assert_eq!(
                [play[0][i], play[1][i]],
                [check[i], 1.0 - check[i]],
                "{}",
                order[i]
            );
        }

        // a solve leaves hands that mirror each other a little apart: they get
        // their average, and only hands that were meant to differ are refused
        let at = |name: &str| order.iter().position(|n| *n == name).unwrap();
        let (twin, other) = (at("Td9d"), at("Ts9s"));
        for apart in [0.0004, 0.05] {
            let mut rows = [vec![0.3; NUM_COMBOS], vec![0.7; NUM_COMBOS]];
            rows[0][twin] += apart;
            rows[1][twin] -= apart;
            let said = chat.ask(&line("r:0", &rows)).remove(0);
            if apart > 0.01 {
                assert!(said.contains("Td9d is mirrored by Ts9s"), "{said}");
            }
            let play = chat.rows("show_strategy r:0");
            assert_eq!(play[0][twin], play[0][other], "{said}");
            assert!((play[0][twin] - 0.3002).abs() < 1e-6, "{}", play[0][twin]);
        }

        // one mix for every hand
        let said = chat.ok("set_strategy r:0 0.25 0.75");
        assert_eq!(said, ["frequencies: 0.25 0.75", "set_strategy ok!"]);
        // some hands only; the others stay
        chat.ok("set_strategy r:0 AA 1 0 Td9d 0 1 Ts9s 0 1");
        let play = chat.rows("show_strategy r:0");
        for (hand, bets) in [("AsAh", 0.0), ("Td9d", 1.0), ("Tc9c", 0.75), ("KdKc", 0.75)] {
            let i = order.iter().position(|n| *n == hand).unwrap();
            assert_eq!(play[1][i], bets, "{hand}");
        }

        let mirror = chat.error("set_strategy r:0 Td9d 1 0");
        assert!(mirror.contains("Td9d is mirrored by Ts9s"), "{mirror}");
        for (line, why) in [
            ("set_strategy r:0 QQ 1 0", "no QQ in OOP's range here"),
            (
                "set_strategy r:0:c:c:Ah AhAs 1 0",
                "no AhAs in OOP's range here",
            ),
            ("set_strategy r:0 AA 1 x", "\"x\" is not a number"),
            ("set_strategy r:0 AA 0 0", "AdAc takes no action at all"),
            ("set_strategy r:0:b10:c 1", "nobody acts at r:0:b10:c"),
            (
                "set_strategy r:0 0.1 0.2 0.3",
                "expected 2 frequencies, 2 rows of 1326, or hands with 2 frequencies each; \
                 got 3 words",
            ),
        ] {
            assert_eq!(chat.error(line), why, "{line}");
        }
        assert_eq!(
            chat.rows("show_strategy r:0"),
            play,
            "errors change nothing"
        );
    });
}

#[test]
fn a_saved_tree_comes_back() {
    watched(|| {
        let dir = folder("saves");
        let place = |name: &str| dir.join(name).to_str().unwrap().to_string();
        for storage in ["i16", "f32"] {
            let mut chat = Chat::new();
            chat.ok(&format!("set_storage {storage}"));
            chat.all(SPOT);
            chat.ok("solve_sync 60");
            chat.ok("lock_node r:0:c:b10");
            let ids = ["r:0", "r:0:c", "r:0:c:b10", "r:0:c:b10:c:9s"];
            let read = |chat: &mut Chat| -> (Vec<Vec<f32>>, Vec<f64>) {
                let play = ids
                    .iter()
                    .flat_map(|id| chat.rows(&format!("show_strategy {id}")));
                let play = play.collect();
                let results = chat.ok("calc_results");
                let keys = ["iteration", "OOP EV", "IP EV", "exploit_pct"];
                (play, keys.iter().map(|k| number(&results, k)).collect())
            };
            let (play, results) = read(&mut chat);
            let settings = chat.ok("show_metadata");

            let small = place("a small one.gto");
            let full = place("full.gto");
            chat.ok(&format!("dump_tree \"{small}\""));
            chat.ok(&format!("dump_tree \"{small}\" small")); // over the first
            chat.ok(&format!("dump_tree \"{full}\" FULL"));
            assert_eq!(chat.ok("free_tree"), ["free_tree ok!"]);
            assert!(chat.error("calc_results").starts_with("there is no tree"));

            // into the same session and into one that knows nothing
            for (file, most) in [(&full, 0.0), (&small, 2e-3)] {
                let mut stranger = Chat::new();
                stranger.ok(&format!("set_storage {storage}"));
                stranger.ok("set_accuracy 0");
                for chat in [&mut chat, &mut stranger] {
                    let said = chat.ok(&format!("load_tree \"{file}\""));
                    assert_eq!(number(&said, "iteration"), 60.0);
                    // a full save is exact, but for the rounding to 16 bits
                    let most = if storage == "i16" { 2e-3 } else { most };
                    let (loaded, again) = read(chat);
                    for (x, y) in play.iter().flatten().zip(loaded.iter().flatten()) {
                        assert!((x - y).abs() <= most, "{file} {storage}: {x} became {y}");
                    }
                    for (x, y) in results.iter().zip(&again) {
                        assert!((x - y).abs() as f32 <= 50.0 * most, "{file}: {x}, then {y}");
                    }
                    assert_eq!(chat.ok("show_node r:0:c:b10")[5], "flags: locked");
                    assert_eq!(chat.ok("show_metadata"), settings);
                    chat.ok("solve_sync 5");
                }
                // the settings are the tree's: the next one is the same again
                let nodes = stranger.number("build_tree", "nodes");
                assert_eq!(chat.number("build_tree", "nodes"), nodes);
                assert_eq!(chat.number("calc_results", "iteration"), 0.0);
            }

            // before the first round too
            chat.ok(&format!("dump_tree \"{small}\""));
            let said = chat.ok(&format!("load_tree \"{small}\""));
            assert_eq!(number(&said, "iteration"), 0.0);
        }
        std::fs::remove_dir_all(dir).unwrap();
    });
}

/// Tournament prizes and side games have no command, but the app saves them.
#[test]
fn a_save_brings_along_what_no_command_sets() {
    watched(|| {
        let dir = folder("prizes");
        let save = dir.join("save.gto").to_str().unwrap().to_string();
        let bare = config().tree;
        for (tree, what) in [
            (bare.clone(), None),
            (
                TreeConfig {
                    icm: Some(PostflopIcm {
                        before_hand: None,
                        payouts: vec![50.0, 30.0, 20.0],
                        behind: Some(vec![60.0, 90.0]),
                        others: vec![45.0],
                        field_groups: vec![],
                        bounties: None,
                    }),
                    ..bare.clone()
                },
                Some("tournament prizes"),
            ),
            (
                TreeConfig {
                    side_gains: Some(vec![vec![3.0, -3.0], vec![-1.0, 1.0]]),
                    ..bare.clone()
                },
                Some("a side game"),
            ),
            (
                TreeConfig {
                    seven_deuce: Some(SevenDeucePrize {
                        gain: 9.0,
                        pay: 9.0,
                        suited: true,
                    }),
                    ..bare.clone()
                },
                Some("the seven-deuce prize"),
            ),
            (
                TreeConfig {
                    add_allin: true,
                    ..bare
                },
                Some("all-in beside every bet and raise"),
            ),
        ] {
            let config = SpotConfig {
                // as the text box of the app lets it be written
                range_oop: "AA,KK:0.5\r\nQJs, T9s\n\n72s\n".to_string(),
                tree,
                ..config()
            };
            let spot = Arc::new(Spot::new(config).unwrap());
            let mut engine = Solver::with_storage(spot, Storage::Compressed);
            engine.save_small(&save, None).unwrap();

            let mut chat = Chat::new();
            chat.ok("set_accuracy 0");
            chat.ok(&format!("load_tree \"{save}\""));
            let range = chat.setting("set_range OOP");
            assert_eq!(range, "AA,KK:0.5 QJs, T9s 72s", "one line");
            let shown = chat.ok("show_metadata");
            let said: Vec<&str> = (shown.iter())
                .filter_map(|line| line.strip_prefix("# from the loaded save: "))
                .collect();
            assert_eq!(said, Vec::from_iter(what));
            // they go into the next tree too, and it is solved with them
            chat.ok("build_tree");
            chat.ok("solve_sync 30");
            solve_on(&mut engine, 30);
            let results = chat.ok("calc_results");
            let gap = engine.exploitability();
            assert_eq!(number(&results, "exploit_chips"), gap, "{what:?}");
            let root = engine.node_view(&[]).unwrap();
            for (p, who) in ["OOP", "IP"].into_iter().enumerate() {
                let ev = chat.rows(&format!("calc_ev {who} r:0"));
                let of = |h: &HandView| h.ev.unwrap_or(f32::NAN);
                assert_row(&ev[0], &root, p, f32::NAN, who, of);
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    });
}

#[test]
fn a_file_that_cannot_be_read_or_written_leaves_the_tree_alone() {
    let dir = folder("bad-files");
    let quoted = |name: &str| format!("\"{}\"", dir.join(name).display());
    let mut chat = Chat::with_tree();
    chat.ok("solve_sync 10");
    let results = chat.ok("calc_results");
    let settings = chat.ok("show_metadata");
    for kind in ["small", "full"] {
        chat.ok(&format!("dump_tree {} {kind}", quoted(kind)));
        let whole = std::fs::read(dir.join(kind)).unwrap();
        for (i, cut) in [0, 5, 10, 200, whole.len() / 2, whole.len() - 1]
            .into_iter()
            .enumerate()
        {
            let part = format!("{kind}{i}");
            std::fs::write(dir.join(&part), &whole[..cut]).unwrap();
            let why = chat.error(&format!("load_tree {}", quoted(&part)));
            assert!(why.starts_with("cannot load "), "{why}");
        }
    }
    std::fs::write(dir.join("notes.txt"), "not a save at all").unwrap();
    std::fs::create_dir(dir.join("folder")).unwrap();
    let files = || std::fs::read_dir(&dir).unwrap().count();
    let before = files();
    let spaces = "a path with spaces needs quotes around it";
    for (command, args, why) in [
        ("load_tree", quoted("notes.txt"), "not a solver save file"),
        ("load_tree", quoted("nowhere.gto"), "cannot load "),
        ("load_tree", quoted("folder"), "cannot load "),
        ("dump_tree", quoted("folder"), "cannot save "),
        ("dump_tree", quoted("no/such/folder.gto"), "cannot save "),
        // a slip must not pass for a part of the name
        (
            "dump_tree",
            quoted("x.gto") + " ful",
            "comes small or full, not \"ful\"",
        ),
        ("dump_tree", quoted("x.gto") + " full full", spaces),
        ("dump_tree", "my spot.gto".into(), spaces),
        ("load_tree", "my spot.gto".into(), spaces),
        ("load_tree", quoted("small") + " full", spaces),
        ("dump_tree", "\"x.gto".into(), "usage: dump_tree <path>"),
        ("dump_tree", "".into(), "usage: dump_tree <path>"),
        ("load_tree", "".into(), "usage: load_tree <path>"),
        ("load_tree", "\"\"".into(), "usage: load_tree <path>"),
    ] {
        let said = chat.error(&format!("{command} {args}"));
        assert!(said.contains(why), "{command} {args}: {said}");
    }
    assert_eq!(files(), before, "nothing was written");
    assert_eq!(chat.ok("calc_results"), results);
    assert_eq!(chat.ok("show_metadata"), settings);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_wrong_line_is_one_error_and_the_session_goes_on() {
    let mut chat = Chat::new();
    let no_tree = "there is no tree; call build_tree or load_tree first";
    for line in [
        "go",
        "stop",
        "wait_for_solver",
        "solve_sync 5",
        "show_node r:0",
        "show_children r:0",
        "show_strategy r:0",
        "show_range OOP r:0",
        "calc_ev IP r:0",
        "calc_results",
        "lock_node r:0",
        "set_strategy r:0 1 0",
        "unlock_node r:0",
        "clear_locks",
        "dump_tree x.gto",
    ] {
        assert_eq!(chat.error(line), no_tree, "{line}");
    }
    chat.ok("set_pot 20");
    assert_eq!(
        chat.error("build_tree"),
        "not set yet: set_board, set_eff_stack, set_range OOP, set_range IP"
    );

    chat.all(SPOT);
    let settings = chat.ok("show_metadata");
    for (line, why) in [
        ("fly_to_the_moon", "unknown command \"fly_to_the_moon\""),
        ("ERROR", "unknown command"),
        ("is_ready now", "usage: is_ready"),
        ("set_board", "a board has 3 to 5 cards, not 0"),
        ("set_board Ks 7s", "a board has 3 to 5 cards, not 2"),
        (
            "set_board Ks 7s 2d 3d 4d 5d",
            "a board has 3 to 5 cards, not 6",
        ),
        ("set_board Ks 7s Ks", "duplicate card"),
        ("set_board Ks 7s 2x", "invalid suit"),
        ("set_board Ks 7s 2", "invalid card"),
        ("set_board Кс7s2d", "invalid"),
        ("set_pot", "usage: set_pot <pot> | <oop> <ip> <dead>"),
        ("set_pot 1 2", "usage: set_pot"),
        ("set_pot 1 2 3 4", "usage: set_pot"),
        ("set_pot 0", "the pot must be above 0"),
        ("set_pot 0 0 0", "the pot must be above 0"),
        ("set_pot 5 -5 60", "-5 is below 0"),
        ("set_pot -5", "-5 is below 0"),
        ("set_pot sixty", "\"sixty\" is not a number"),
        ("set_pot inf", "\"inf\" is not a number"),
        ("set_pot nan", "\"nan\" is not a number"),
        ("set_eff_stack 0", "the stack must be above 0"),
        ("set_eff_stack 1 2", "usage: set_eff_stack"),
        ("set_range", "usage: set_range"),
        ("set_range BTN AA", "usage: set_range"),
        ("set_bet_sizes OOP flop bet", "usage: set_bet_sizes"),
        ("set_bet_sizes OOP preflop bet 50", "usage: set_bet_sizes"),
        ("set_bet_sizes OOP flop call 50", "usage: set_bet_sizes"),
        (
            "set_bet_sizes OOP flop bet fifty",
            "invalid size token \"fifty\"",
        ),
        (
            "set_bet_sizes OOP flop bet -50",
            "must be a positive finite number",
        ),
        ("set_bet_sizes OOP river bet 2x", "only for raises"),
        ("set_bet_sizes OOP flop raise 1x", "raise multiple must be"),
        ("set_bet_sizes OOP flop donk 50", "only OOP can donk"),
        ("set_bet_sizes IP turn donk 50", "only OOP can donk"),
        (
            "set_max_raises 256",
            "a street has 0 to 255 raises, not \"256\"",
        ),
        ("set_max_raises -1", "a street has 0 to 255 raises"),
        ("set_allin_threshold 0", "above 0% and at most 100%"),
        ("set_allin_threshold 101", "above 0% and at most 100%"),
        ("set_rake 5", "usage: set_rake"),
        ("set_rake 1 0", "1% needs its % sign"),
        ("set_rake -5 0", "0% to below 100%"),
        ("set_rake 5 -1", "-1 is below 0"),
        ("set_algorithm magic", "unknown algorithm \"magic\""),
        ("set_accuracy", "usage: set_accuracy"),
        ("set_accuracy -1%", "-1 is below 0"),
        ("set_accuracy a bit", "\"a\" is not a number"),
        ("set_threads", "\"\" is not a number of threads"),
        ("set_threads many", "\"many\" is not a number of threads"),
        ("set_threads -1", "\"-1\" is not a number of threads"),
        ("set_storage f64", "usage: set_storage <i16|f32>"),
        ("set_end_string", "usage: set_end_string <marker>"),
        ("go 0", "\"0\" is not a whole number from 1 to 4294967295"),
        ("go 1.5", "\"1.5\" is not a whole number"),
        ("go 99999999999", "\"99999999999\" is not a whole number"),
        ("go 5 hands", "usage: go"),
        ("go 0 seconds", "the time must be above 0"),
        ("go 1e300 minutes", ""),
        ("show_node", "usage: show_node <node>"),
        ("show_node r:0 r:0", "usage: show_node <node>"),
        ("show_node 0", "a node id starts with r:0, not with \"0\""),
        (
            "show_node r:0:",
            "no \"\" at r:0, only c (Check), b10 (Bet 10 (50%))",
        ),
        ("show_node r:0:f", "no \"f\" at r:0"),
        ("show_node r:0:a2", "no \"a2\" at r:0"),
        ("show_node r:0:a99999999999999999999", "at r:0, only"),
        ("show_node r:0:b", "no \"b\" at r:0"),
        ("show_node r:0:b11", "no \"b11\" at r:0"),
        ("show_node r:0:bnan", "no \"bnan\" at r:0"),
        ("show_node r:0:9d", "no \"9d\" at r:0"),
        (
            "show_node r:0:c:c:b10",
            "no \"b10\" at r:0:c:c, only a card, like 2d",
        ),
        ("show_node r:0:c:c:Th", "no \"Th\" at r:0:c:c"),
        ("show_node r:0:c:c:я", "at r:0:c:c"),
        ("show_node r:0:b10:f:c", "the hand is over at r:0:b10:f"),
        (
            "show_node r:0:c:c:9d:c:c:c",
            "the hand is over at r:0:c:c:9d:c:c",
        ),
        ("show_range r:0", "usage: show_range <OOP|IP> <node>"),
        ("show_range OOP", "usage: show_range <OOP|IP> <node>"),
        ("calc_ev BB r:0", "usage: calc_ev <OOP|IP> <node>"),
        ("set_strategy r:0", "usage: set_strategy"),
        ("lock_node", "usage: lock_node"),
        ("unlock_node r:0:x", "no \"x\" at r:0"),
        ("unlock_node r:0:c:c", "removed"),
    ] {
        if why == "removed" {
            chat.ok(line); // nothing is locked there, which is no mistake
            continue;
        }
        let said = chat.error(line);
        assert!(said.contains(why), "{line}: {said}");
    }
    assert_eq!(chat.ok("is_ready"), ["is_ready ok!"]);
    assert_eq!(chat.ok("show_metadata"), settings, "errors change nothing");

    // what only the build can tell leaves the old tree
    {
        let mut chat = Chat::with_tree();
        chat.ok("set_range OOP Th9h,2c4c");
        let said = chat.error("build_tree");
        assert!(said.contains("OOP range has no combos left"), "{said}");
        chat.ok("show_strategy r:0");
    }
}

/// Keeps what was written, and what of it had been flushed.
#[derive(Default)]
struct Paper {
    text: Vec<u8>,
    flushed: Vec<usize>,
}

impl Write for Paper {
    fn write(&mut self, part: &[u8]) -> std::io::Result<usize> {
        self.text.extend_from_slice(part);
        Ok(part.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.flushed.push(self.text.len());
        Ok(())
    }
}

#[test]
fn replies_are_framed_and_flushed() {
    // a byte order mark, line ends of Windows, blank lines, comments, tabs,
    // bytes that are no text, and a last line without an end
    let mut input =
        b"\xef\xbb\xbfis_ready\r\n\r\n   \n# nothing\n\tset_eff_stack \t 5 \r\n".to_vec();
    input.extend(b"set_\xff\xfe\nset_end_string -- done --\nis_ready\nbad\nset_end_string END\n");
    input.extend(b"exit\nis_ready");
    let mut paper = Paper::default();
    let mut session = UpiSession::new(UpiOptions::default());
    session.run(&input[..], &mut paper).unwrap();
    let replies = [
        "is_ready ok!\nEND\n",
        "set_eff_stack ok!\nEND\n",
        "ERROR: unknown command \"set_\u{fffd}\u{fffd}\"\nEND\n",
        "set_end_string ok!\n-- done --\n",
        "is_ready ok!\n-- done --\n",
        "ERROR: unknown command \"bad\"\n-- done --\n",
        "set_end_string ok!\nEND\n",
        "exit ok!\nEND\n",
    ];
    assert_eq!(String::from_utf8(paper.text).unwrap(), replies.concat());
    // a script that waits for a reply must get all of it, and nothing is
    // written in two pieces
    let mut end = 0;
    let ends = replies.map(|reply| {
        end += reply.len();
        end
    });
    assert_eq!(paper.flushed, ends);

    let mut paper = Paper::default();
    let mut session = UpiSession::new(UpiOptions::default());
    session.run(&b"show_version"[..], &mut paper).unwrap();
    let version = String::from_utf8(paper.text).unwrap();
    let log = concat!(env!("CARGO_MANIFEST_DIR"), "/../../CHANGELOG.md");
    let log = std::fs::read_to_string(log).unwrap();
    let newest = log.lines().find_map(|l| l.strip_prefix("## ")).unwrap();
    let newest = newest.split(' ').next().unwrap();
    assert_eq!(version, format!("GTOpen {newest}\nEND\n"));
}

/// The real program. A line that gets no answer in time fails the test, and a
/// program that is still there at its end is stopped.
struct Program {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: mpsc::Receiver<String>,
}

impl Program {
    fn start(options: &[&str], env: &[(&str, &str)]) -> Program {
        let mut command = Command::new(env!("CARGO_BIN_EXE_solve-cli"));
        for name in [
            "SOLVER_ALGO",
            "SOLVER_GPU",
            "SOLVER_ISO",
            "SOLVER_MEM_MB",
            "SOLVER_STORAGE",
        ] {
            command.env_remove(name);
        }
        let mut child = (command.arg("upi").args(options))
            .env("SOLVER_THREADS", "2")
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let (send, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        Program {
            stdin: child.stdin.take(),
            child,
            lines,
        }
    }

    fn ask(&mut self, line: &str) -> Vec<String> {
        writeln!(self.stdin.as_ref().unwrap(), "{line}").unwrap();
        let mut reply = Vec::new();
        loop {
            match self.lines.recv_timeout(PATIENCE) {
                Ok(end) if end == "END" => return reply,
                Ok(more) => reply.push(more),
                Err(e) => panic!("{line}: {e} after {reply:?}"),
            }
        }
    }

    /// Let the script end, and see how the program does.
    fn end(mut self) -> ExitStatus {
        drop(self.stdin.take());
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return status;
            }
            assert!(start.elapsed() < PATIENCE, "still running");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

#[test]
fn the_program_answers_as_a_session_does() {
    watched(|| {
        let script = "\
show_node r:0
go 40
wait_for_solver
calc_results
show_node r:0:c
show_children r:0:c
show_strategy r:0:c:b10
show_range OOP r:0:c:b10:c:9s
calc_ev OOP r:0:c:b10:c:9s
calc_ev IP r:0
lock_node r:0 1 0
solve_sync 30
calc_results
show_strategy r:0
clear_locks
nonsense
show_metadata";
        for (options, env, storage) in [
            (&[][..], &[][..], "i16"),
            (&["--f32"], &[], "f32"),
            (&["--compressed"], &[("SOLVER_STORAGE", "f32")], "i16"),
            (&[], &[("SOLVER_STORAGE", "f32")], "f32"),
        ] {
            let mut program = Program::start(options, env);
            let mut chat = Chat::new();
            chat.ok(&format!("set_storage {storage}"));
            for line in SPOT.lines().chain(script.lines()) {
                assert_eq!(program.ask(line), chat.ask(line), "{options:?} {line}");
            }
            assert_eq!(program.ask("exit"), ["exit ok!"]);
            assert!(program.end().success());
        }
        let bad = Command::new(env!("CARGO_BIN_EXE_solve-cli"))
            .args(["upi", "--fast"])
            .output()
            .unwrap();
        assert_eq!(bad.status.code(), Some(1));
        assert!(String::from_utf8_lossy(&bad.stderr).contains("unknown option --fast"));
    });
}

#[test]
fn the_program_starts_with_the_settings_of_its_environment() {
    let env = [
        ("SOLVER_ISO", "0"),
        ("SOLVER_ALGO", "cfr+"),
        ("SOLVER_STORAGE", "f32"),
    ];
    let mut program = Program::start(&[], &env);
    for line in SPOT.lines() {
        program.ask(line);
    }
    let shown = program.ask("show_metadata");
    for line in ["set_algorithm cfr+", "set_storage f32"] {
        assert!(shown.contains(&line.to_string()), "{line}: {shown:?}");
    }
    // without the suit symmetry a hand may be locked without its mirror
    let said = program.ask("set_strategy r:0 Td9d 1 0");
    assert_eq!(said.last().unwrap(), "set_strategy ok!", "{said:?}");
    assert!(program.end().success());
}

#[test]
fn the_program_ends_in_the_middle_of_a_solve() {
    for last in ["", "exit", "quit"] {
        let mut program = Program::start(&[], &[]);
        for line in SPOT.lines().chain(["go"]) {
            program.ask(line);
        }
        if !last.is_empty() {
            assert_eq!(program.ask(last), [format!("{last} ok!")]);
        }
        let status = program.end();
        assert_eq!(status.code(), Some(0), "{last:?}");
    }
}

#[test]
fn a_tree_there_is_no_memory_for_is_refused() {
    let dir = folder("memory");
    let save = dir.join("save.gto");
    let save = save.to_str().unwrap();
    let mut chat = Chat::with_tree();
    chat.ok(&format!("dump_tree \"{save}\""));
    let mut program = Program::start(&[], &[("SOLVER_MEM_MB", "0.2")]);
    let (build, before) = {
        let lines: Vec<&str> = SPOT.lines().collect();
        (lines[lines.len() - 1], lines[..lines.len() - 1].to_vec())
    };
    for line in before {
        program.ask(line);
    }
    for line in [build, &format!("load_tree \"{save}\"")] {
        let said = program.ask(line).join("\n");
        assert!(said.starts_with("ERROR: "), "{line}: {said}");
        assert!(said.contains("too large"), "{line}: {said}");
    }
    // one that fits
    program.ask("set_board Th 9h 2c 4c 5d");
    let said = program.ask("build_tree");
    assert_eq!(said.last().unwrap(), "build_tree ok!", "{said:?}");
    assert!(program.end().success());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn the_manual_names_every_command_and_its_example_runs() {
    let manual = include_str!("../../../docs/upi.md").replace("\r\n", "\n");
    for (name, _) in commands() {
        let named = [" ", "`"]
            .iter()
            .any(|end| manual.contains(&format!("`{name}{end}")));
        assert!(named, "docs/upi.md does not name {name}");
    }
    watched(move || {
        let (_, rest) = manual.split_once("```text\n").unwrap();
        let (example, _) = rest.split_once("```").unwrap();
        let mut chat = Chat::new();
        let mut results = Vec::new();
        for line in example.lines() {
            if !line.is_empty() && !line.starts_with('#') {
                let reply = chat.ok(line);
                if line == "calc_results" {
                    results.push(number(&reply, "OOP EV"));
                }
            }
        }
        // a player who may not bet cannot do better than one who may
        assert_eq!(results.len(), 2);
        assert!(results[1] <= results[0] + 0.3, "{results:?}");
    });
}

#[test]
fn audit_regressions_mirrors_bet_sizes_pot_overflow_and_zero_reach() {
    // 1. Malformed bet sizes & pot overflow are rejected cleanly
    let mut chat = Chat::new();
    for bad in [
        "set_bet_sizes OOP flop bet %",
        "set_bet_sizes OOP flop bet 50%75%",
        "set_bet_sizes OOP flop bet %50",
        "set_bet_sizes OOP flop bet 2x",
        "set_pot 1e308 1e308 0",
    ] {
        let err = chat.error(bad);
        assert!(!err.is_empty(), "{bad}: {err}");
    }
    let big_pot = chat.ok("set_pot 1e303 0 0");
    assert!(
        !big_pot[0].contains("inf") && !big_pot[0].contains("NaN"),
        "{big_pot:?}"
    );

    // 2. Non-iso session preserves distinct suit-mirrored strategies within MIRROR_SLACK
    //    and rejects negative / all-zero / opposite-unnormalized 1326-row inputs
    let mut non_iso = Chat(UpiSession::new(UpiOptions {
        storage: Storage::F32,
        algo: solver::Algorithm::Dcfr,
        use_isomorphism: false,
    }));
    for line in [
        "set_board Th 9h 2c 4c 5h",
        "set_pot 10",
        "set_eff_stack 20",
        "set_range OOP Td9d,Ts9s,AA",
        "set_range IP KK,QQ",
        "set_bet_sizes OOP river bet 50",
        "build_tree",
    ] {
        non_iso.ok(line);
    }
    let meta = non_iso.ok("show_metadata");
    assert!(
        meta.iter().any(|l| l == "# suit isomorphism: off"),
        "{meta:?}"
    );
    let idx_dd = solver::combo_index(
        solver::card_from_str("Td").unwrap(),
        solver::card_from_str("9d").unwrap(),
    );
    let idx_ss = solver::combo_index(
        solver::card_from_str("Ts").unwrap(),
        solver::card_from_str("9s").unwrap(),
    );
    let make_rows = |a_dd: f32, b_dd: f32, a_ss: f32, b_ss: f32| {
        let mut r0 = vec![0.5f32; solver::NUM_COMBOS];
        let mut r1 = vec![0.5f32; solver::NUM_COMBOS];
        r0[idx_dd] = a_dd;
        r1[idx_dd] = b_dd;
        r0[idx_ss] = a_ss;
        r1[idx_ss] = b_ss;
        let all: Vec<String> = r0.iter().chain(&r1).map(|x| x.to_string()).collect();
        format!("set_strategy r:0 {}", all.join(" "))
    };
    // Distinct mirrors within 0.01 must NOT be averaged when isomorphism is off
    non_iso.ok(&make_rows(0.0, 1.0, 0.009, 0.991));
    let strat = non_iso.ok("show_strategy r:0");
    let row0: Vec<f64> = strat[0]
        .split_whitespace()
        .map(|x| x.parse().unwrap())
        .collect();
    assert!((row0[idx_dd] - 0.0).abs() < 1e-6, "Td9d={}", row0[idx_dd]);
    assert!((row0[idx_ss] - 0.009).abs() < 1e-5, "Ts9s={}", row0[idx_ss]);

    // Negative / all-zero combos must be rejected even on an iso board
    let mut iso = Chat::new();
    for line in [
        "set_board Th 9h 2c 4c 5h",
        "set_pot 10",
        "set_eff_stack 20",
        "set_range OOP Td9d,Ts9s,AA",
        "set_range IP KK,QQ",
        "set_bet_sizes OOP river bet 50",
        "build_tree",
    ] {
        iso.ok(line);
    }
    assert!(iso
        .error(&make_rows(-0.003, 1.003, 0.005, 0.995))
        .contains("negative"));
    assert!(iso
        .error(&make_rows(0.0, 0.0, 0.005, 0.005))
        .contains("no action"));
    assert!(!iso.error(&make_rows(0.001, 0.009, 0.009, 0.001)).is_empty());

    // 3. Per-hand syntax with 884 combos on a 2-action node (884 * 3 == 2 * 1326) works
    let mut wide = Chat::new();
    for line in [
        "set_board Th 9d 2c 4s 5h",
        "set_pot 10",
        "set_eff_stack 20",
        "set_range OOP 22+,A2s+,K2s+,Q2s+,J2s+,T2s+,92s+,82s+,72s+,62s+,52s+,42s+,32s,A2o+,K2o+,Q2o+,J2o+,T2o+,92o+,82o+,72o+,62o+,52o+,42o+,32o",
        "set_range IP KK,QQ",
        "set_bet_sizes OOP river bet 50",
        "build_tree",
    ] {
        wide.ok(line);
    }
    let board_mask = [
        solver::card_from_str("Th").unwrap(),
        solver::card_from_str("9d").unwrap(),
        solver::card_from_str("2c").unwrap(),
        solver::card_from_str("4s").unwrap(),
        solver::card_from_str("5h").unwrap(),
    ];
    let mut live_combos = Vec::new();
    for i in 0..solver::NUM_COMBOS {
        let (c1, c2) = solver::combo_from_index(i);
        if !board_mask.contains(&c1) && !board_mask.contains(&c2) {
            live_combos.push(solver::combo_to_string(c1, c2));
            if live_combos.len() == 884 {
                break;
            }
        }
    }
    assert_eq!(live_combos.len(), 884);
    let args: String = live_combos
        .iter()
        .map(|c| format!("{c} 0.5 0.5"))
        .collect::<Vec<_>>()
        .join(" ");
    assert_eq!(args.split_whitespace().count(), 2 * solver::NUM_COMBOS);
    wide.ok(&format!("set_strategy r:0 {args}"));

    // 4. Zero-reach locked node still reports na frequencies
    let mut zr = Chat::with_tree();
    zr.ok("lock_node r:0 1 0");
    let reply = zr.ok("lock_node r:0:b10:c:9d 0.3 0.7");
    let freqs = reply[0].strip_prefix("frequencies: ").unwrap();
    assert_eq!(freqs.split_whitespace().count(), 2, "{reply:?}");

    // 5. Loading a non-iso save does not permanently disable isomorphism for later builds
    let dir = folder("iso_restore");
    let save = dir.join("non_iso.gto");
    let save = save.to_str().unwrap();
    non_iso.ok(&format!("dump_tree \"{save}\""));
    iso.ok(&format!("load_tree \"{save}\""));
    let meta_loaded = iso.ok("show_metadata");
    assert!(
        meta_loaded.iter().any(|l| l == "# suit isomorphism: off"),
        "{meta_loaded:?}"
    );
    iso.ok("build_tree");
    let meta_rebuilt = iso.ok("show_metadata");
    assert!(
        !meta_rebuilt.iter().any(|l| l == "# suit isomorphism: off"),
        "{meta_rebuilt:?}"
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(feature = "card")]
#[test]
#[ignore = "needs a graphics card"]
fn gpu_solves_a_tree_built_line_by_line() {
    // The first short solve in a fresh process must get a turn on the card.
    watched(|| {
        let mut p = Program::start(&[], &[("SOLVER_GPU", "1")]);
        for line in BY_LINE.lines().chain(["build_tree", "go 0.5 seconds"]) {
            let reply = p.ask(line);
            assert!(!reply[0].starts_with("ERROR"), "{line}: {reply:?}");
        }
        let timed = p.ask("wait_for_solver");
        assert!(number(&timed, "iteration") > 0.0, "{timed:?}");
        assert!(p.end().success());
    });

    // Go straight to GpuSolver: a fallback to the processor must not pass.
    let dir = folder("gpu_lines");
    let file = dir.join("lines.gto");
    let file = file.to_str().unwrap();
    let mut chat = Chat::new();
    chat.all(BY_LINE);
    chat.ok("build_tree");
    assert_eq!(chat.children("r:0:b10:c:9d:b20")[2], "r:0:b10:c:9d:b20:b60");
    chat.ok(&format!("dump_tree \"{file}\" full"));
    let mut cpu = Solver::load(file).unwrap();
    let mut host = Solver::new(Arc::clone(&cpu.spot));
    assert_eq!(host.spot.config.tree.lines().add_lines.len(), 5);
    let mut gpu = solver::gpu::GpuSolver::new(&host).unwrap();
    for _ in 0..300 {
        gpu.iterate().unwrap();
    }
    let device_gap = gpu.exploitability(&host).unwrap();
    gpu.sync_to_cpu(&mut host).unwrap();
    assert_eq!(host.iteration, 300);
    host.ensure_symmetric();
    solve_on(&mut cpu, 300);
    let result = |solver: &Solver| {
        let [oop, ip] = root_evs(&solver.node_view(&[]).unwrap());
        let gap = solver.exploitability();
        assert!(gap.abs() < 0.001 * 20.0, "gap: {gap}");
        assert!((oop + ip - 20.0).abs() < 1e-4);
        [oop, ip, gap]
    };
    let (a, b) = (result(&cpu), result(&host));
    eprintln!("OOP EV, IP EV, gap in chips: CPU {a:?}, GPU {b:?}, device gap {device_gap}");
    assert!((b[2] - device_gap).abs() < 1e-4);
    for (x, y) in a.into_iter().zip(b) {
        assert!((x - y).abs() < 0.01, "CPU {x}, GPU {y}");
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[cfg(feature = "card")]
#[test]
fn gpu_matches_cpu_with_and_without_a_lock() {
    if solver::gpu::vram_info_mb().is_none() {
        eprintln!("skipping gpu_matches_cpu_with_and_without_a_lock: no usable graphics card");
        return;
    }
    watched(|| {
        let dir = folder("gpu_parity");
        let run = |args: &[&str], gpu: &str, save_name: &str| {
            let mut p = Program::start(args, &[("SOLVER_GPU", gpu)]);
            for line in SPOT.lines() {
                let r = p.ask(line);
                assert!(!r[0].starts_with("ERROR"), "gpu={gpu} {line}: {r:?}");
            }
            let r1 = p.ask("solve_sync 200");
            assert_eq!(r1.last().unwrap(), "solve_sync ok!", "gpu={gpu}: {r1:?}");
            let res1 = p.ask("calc_results");
            let range_root1 = p.ask("show_range OOP r:0");
            let strat_root1 = p.ask("show_strategy r:0");
            let range_river1 = p.ask("show_range OOP r:0:b10:c:9d");
            let strat_river1 = p.ask("show_strategy r:0:b10:c:9d");
            // Suit-mirror river card (9s mirrors 9d on Th 9h 2c 4c) exercises
            // `sync_to_cpu` -> `mark_sym_dirty` -> `ensure_symmetric`.
            let range_mirror1 = p.ask("show_range OOP r:0:b10:c:9s");
            let strat_mirror1 = p.ask("show_strategy r:0:b10:c:9s");

            let lock_reply = p.ask("lock_node r:0 0.25 0.75");
            assert_eq!(
                lock_reply.last().unwrap(),
                "lock_node ok!",
                "gpu={gpu}: {lock_reply:?}"
            );
            let r2 = p.ask("solve_sync 200");
            assert_eq!(r2.last().unwrap(), "solve_sync ok!", "gpu={gpu}: {r2:?}");
            let res2 = p.ask("calc_results");
            let strat_locked = p.ask("show_strategy r:0");
            let range_resp = p.ask("show_range IP r:0:b10");
            let strat_resp = p.ask("show_strategy r:0:b10");

            let save_path = dir.join(save_name);
            let save_str = save_path.to_str().unwrap();
            let d = p.ask(&format!("dump_tree \"{save_str}\""));
            assert_eq!(d.last().unwrap(), "dump_tree ok!", "gpu={gpu}: {d:?}");
            let l = p.ask(&format!("load_tree \"{save_str}\""));
            assert_eq!(l.last().unwrap(), "load_tree ok!", "gpu={gpu}: {l:?}");
            let res_loaded = p.ask("calc_results");

            // pcfr+ stays on CPU even with SOLVER_GPU=1: fresh tree must match bit-for-bit
            assert_eq!(
                p.ask("set_algorithm pcfr+").last().unwrap(),
                "set_algorithm ok!"
            );
            assert_eq!(p.ask("build_tree").last().unwrap(), "build_tree ok!");
            let r3 = p.ask("solve_sync 15");
            assert_eq!(r3.last().unwrap(), "solve_sync ok!", "gpu={gpu}: {r3:?}");
            let res_pcfr = p.ask("calc_results");

            assert!(p.end().success());
            (
                res1,
                range_root1,
                strat_root1,
                range_river1,
                strat_river1,
                range_mirror1,
                strat_mirror1,
                lock_reply,
                res2,
                strat_locked,
                range_resp,
                strat_resp,
                res_loaded,
                res_pcfr,
            )
        };

        let close_results = |a: &[String], b: &[String], tol: f64, label: &str| {
            assert_eq!(number(a, "iteration"), number(b, "iteration"), "{label}");
            for key in ["OOP EV", "IP EV", "exploit_chips"] {
                let va = number(a, key);
                let vb = number(b, key);
                assert!(
                    (va - vb).abs() < tol,
                    "{label} {key}: cpu={va} gpu={vb} (diff={:.6})",
                    (va - vb).abs()
                );
            }
        };
        let parse_line = |lines: &[String], label: &str| -> Vec<f64> {
            assert_eq!(lines.len(), 1, "{label} range lines");
            lines[0]
                .split_whitespace()
                .map(|s| s.parse().unwrap())
                .collect()
        };
        // Unreached combos (reach <= 1e-3, e.g. a pure turn check whose river
        // strategy sum quantizes to 0 in i16 and falls back to uniform) do not
        // affect play; verify every live combo plus the reach-weighted mix.
        let close_rows =
            |a: &[String], b: &[String], ra: &[String], rb: &[String], tol: f64, label: &str| {
                assert_eq!(a.len(), b.len(), "{label}");
                let reach_a = parse_line(ra, label);
                let reach_b = parse_line(rb, label);
                assert_eq!(reach_a.len(), reach_b.len(), "{label} reach len");
                let tot_a: f64 = reach_a.iter().sum();
                let tot_b: f64 = reach_b.iter().sum();
                assert!(tot_a > 0.0 && tot_b > 0.0, "{label} empty reach");
                for (r, (sa, sb)) in a.iter().zip(b).enumerate() {
                    let xa: Vec<f64> = sa.split_whitespace().map(|s| s.parse().unwrap()).collect();
                    let xb: Vec<f64> = sb.split_whitespace().map(|s| s.parse().unwrap()).collect();
                    assert_eq!(xa.len(), xb.len(), "{label} row {r}");
                    assert_eq!(xa.len(), reach_a.len(), "{label} row {r} vs reach");
                    let mut max_live = 0.0f64;
                    let mut wa = 0.0f64;
                    let mut wb = 0.0f64;
                    for i in 0..xa.len() {
                        wa += reach_a[i] * xa[i];
                        wb += reach_b[i] * xb[i];
                        if reach_a[i].max(reach_b[i]) > 1e-3 {
                            max_live = max_live.max((xa[i] - xb[i]).abs());
                        }
                    }
                    assert!(
                        max_live < tol,
                        "{label} row {r}: live combo max_diff={max_live}"
                    );
                    let agg_diff = (wa / tot_a - wb / tot_b).abs();
                    assert!(
                        agg_diff < 0.01,
                        "{label} row {r}: reach-weighted diff={agg_diff}"
                    );
                }
            };

        for (tag, args) in [("f32", &["--f32"][..]), ("i16", &[][..])] {
            let cpu = run(args, "0", &format!("cpu_{tag}.gto"));
            let gpu = run(args, "1", &format!("gpu_{tag}.gto"));

            close_results(&cpu.0, &gpu.0, 0.01, &format!("{tag} unlocked"));
            close_rows(
                &cpu.2,
                &gpu.2,
                &cpu.1,
                &gpu.1,
                0.05,
                &format!("{tag} unlocked root strat"),
            );
            close_rows(
                &cpu.4,
                &gpu.4,
                &cpu.3,
                &gpu.3,
                0.08,
                &format!("{tag} unlocked river strat"),
            );
            close_rows(
                &cpu.6,
                &gpu.6,
                &cpu.5,
                &gpu.5,
                0.08,
                &format!("{tag} unlocked suit-mirror river strat"),
            );
            let freqs = |reply: &[String]| -> Vec<f64> {
                reply[0]
                    .strip_prefix("frequencies: ")
                    .unwrap()
                    .split_whitespace()
                    .map(|s| s.parse().unwrap())
                    .collect()
            };
            let (fc, fg) = (freqs(&cpu.7), freqs(&gpu.7));
            assert_eq!(fc.len(), fg.len(), "{tag} lock_node len");
            for (u, v) in fc.iter().zip(&fg) {
                assert!((u - v).abs() < 1e-3, "{tag} lock_node freqs: {u} vs {v}");
            }
            close_results(&cpu.8, &gpu.8, 0.01, &format!("{tag} locked"));
            close_rows(
                &cpu.9,
                &gpu.9,
                &cpu.1,
                &gpu.1,
                0.05,
                &format!("{tag} locked root strat"),
            );
            close_rows(
                &cpu.11,
                &gpu.11,
                &cpu.10,
                &gpu.10,
                0.08,
                &format!("{tag} locked responder strat"),
            );
            close_results(
                &cpu.12,
                &gpu.12,
                0.01,
                &format!("{tag} loaded after dump_tree"),
            );
            assert_eq!(cpu.13, gpu.13, "{tag} pcfr+ bit-exact CPU fallback");
        }

        std::fs::remove_dir_all(dir).unwrap();
    });
}

#[cfg(feature = "card")]
#[test]
fn stop_works_while_waiting_for_the_gpu_turn() {
    if solver::gpu::vram_info_mb().is_none() {
        eprintln!("skipping stop_works_while_waiting_for_the_gpu_turn: no usable graphics card");
        return;
    }
    watched(|| {
        let dir = folder("gpu_turn_stop");
        let lock_path = dir.join("test.lock");
        let holder = solver::gpu_turn::take_at(&lock_path, |_| panic!("lock should be free"));
        assert!(holder.held());

        let mut p = Program::start(
            &[],
            &[
                ("SOLVER_GPU", "1"),
                ("GTOPEN_GPU_TURN", lock_path.to_str().unwrap()),
            ],
        );
        for line in SPOT.lines() {
            let r = p.ask(line);
            assert!(!r[0].starts_with("ERROR"), "{line}: {r:?}");
        }
        assert_eq!(p.ask("go 50").last().unwrap(), "go ok!");
        std::thread::sleep(Duration::from_millis(150));

        let t0 = Instant::now();
        let stopped = p.ask("stop");
        assert!(
            t0.elapsed() < Duration::from_secs(5),
            "stop hung while waiting for GPU turn: {:?}",
            t0.elapsed()
        );
        assert_eq!(stopped.last().unwrap(), "stop ok!", "{stopped:?}");
        assert_eq!(
            number(&stopped, "iteration"),
            0.0,
            "stop while waiting must not start solving: {stopped:?}"
        );

        // a time limit counts from when the card is there
        assert_eq!(p.ask("go 0.5 seconds").last().unwrap(), "go ok!");
        std::thread::sleep(Duration::from_millis(1500));
        drop(holder);
        let timed = p.ask("wait_for_solver");
        assert!(number(&timed, "iteration") > 0.0, "{timed:?}");

        p.ask("build_tree");
        let done = p.ask("solve_sync 20");
        assert_eq!(done.last().unwrap(), "solve_sync ok!", "{done:?}");
        assert_eq!(number(&done, "iteration"), 20.0, "{done:?}");
        assert!(p.end().success());
        std::fs::remove_dir_all(dir).unwrap();
    });
}

/// A real flop tree (`>= 20_000` nodes) in automatic GPU mode (`SOLVER_GPU`
/// unset) must run on the card and keep UPI stdout framing completely clean
/// under both `solve_sync` and asynchronous `go` + `is_ready` + `wait_for_solver`.
#[cfg(feature = "card")]
#[test]
fn auto_gpu_flop_keeps_stdout_framing_clean() {
    if solver::gpu::vram_info_mb().is_none() {
        eprintln!("skipping auto_gpu_flop_keeps_stdout_framing_clean: no usable graphics card");
        return;
    }
    watched(|| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_solve-cli"));
        for name in [
            "SOLVER_ALGO",
            "SOLVER_GPU",
            "SOLVER_GPU_BUDGET_MB",
            "SOLVER_GPU_MEM_MB",
            "SOLVER_ISO",
            "SOLVER_MEM_MB",
            "SOLVER_STORAGE",
        ] {
            command.env_remove(name);
        }
        let mut child = command
            .arg("upi")
            .env("SOLVER_THREADS", "2")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let mut stderr_pipe = child.stderr.take().unwrap();
        let (send, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        let stderr_reader = std::thread::spawn(move || {
            let mut s = String::new();
            std::io::Read::read_to_string(&mut stderr_pipe, &mut s).unwrap();
            s
        });
        let mut ask = |line: &str| -> Vec<String> {
            writeln!(stdin, "{line}").unwrap();
            let mut reply = Vec::new();
            loop {
                match lines.recv_timeout(PATIENCE) {
                    Ok(end) if end == "END" => return reply,
                    Ok(more) => reply.push(more),
                    Err(e) => panic!("{line}: {e} after {reply:?}"),
                }
            }
        };

        let flop_spot = "\
set_board Ks 7s 2d
set_pot 0 0 20
set_eff_stack 60
set_range OOP AA,KK,QQ,JJ,TT,AKs,AQs,KQs
set_range IP AA,KK,QQ,JJ,TT,AKs,AQs,KQs
set_bet_sizes OOP flop bet 50%
set_bet_sizes IP flop bet 50%
set_bet_sizes OOP turn bet 75%
set_bet_sizes IP turn bet 75%
set_bet_sizes OOP river bet 75%
set_bet_sizes IP river bet 75%
set_accuracy 0
build_tree";
        for line in flop_spot.lines() {
            let r = ask(line);
            assert!(!r[0].starts_with("ERROR"), "{line}: {r:?}");
        }

        // 1. Synchronous solve_sync in auto GPU mode: exact 4-line reply, no stray "gpu:" lines.
        let r1 = ask("solve_sync 25");
        assert_eq!(r1.len(), 4, "stray lines in solve_sync stdout: {r1:?}");
        assert_eq!(r1[0], "iteration: 25", "{r1:?}");
        assert!(r1[1].starts_with("exploit_chips: "), "{r1:?}");
        assert!(r1[2].starts_with("exploit_pct: "), "{r1:?}");
        assert_eq!(r1[3], "solve_sync ok!", "{r1:?}");

        // 2. Async `go` + `is_ready` + `wait_for_solver`: background GPU construction
        //    must never inject diagnostic text into stdout between or inside replies.
        let r_go = ask("go 25");
        assert_eq!(r_go, vec!["go ok!"], "{r_go:?}");
        let r_ready = ask("is_ready");
        assert_eq!(r_ready, vec!["is_ready ok!"], "{r_ready:?}");
        let r_wait = ask("wait_for_solver");
        assert_eq!(
            r_wait.len(),
            4,
            "stray lines in wait_for_solver stdout: {r_wait:?}"
        );
        assert_eq!(r_wait[0], "iteration: 50", "{r_wait:?}");
        assert_eq!(r_wait[3], "wait_for_solver ok!", "{r_wait:?}");

        let res = ask("calc_results");
        assert_eq!(number(&res, "iteration"), 50.0, "{res:?}");
        let sum_ev = number(&res, "OOP EV") + number(&res, "IP EV");
        assert!(
            (sum_ev - 20.0).abs() < 0.05,
            "EVs must sum to starting pot 20: {res:?}"
        );

        drop(stdin);
        assert!(child.wait().unwrap().success());
        let stderr = stderr_reader.join().unwrap();
        assert!(
            stderr.contains("gpu: ") && stderr.contains("staging+arenas"),
            "expected auto GPU mode to run the >=20k-node flop on GPU (stderr={stderr:?})"
        );
    });
}

/// Old saves can hold trees that no settings make any more: said until the next
/// tree is built. What counts as no chips left changed for big chips only, so a
/// save in bb that is old in nothing else is not marked.
#[test]
fn a_tree_from_an_older_version_is_marked() {
    let old = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/small_save_v1.bin"
    );
    let said = |chat: &mut Chat| {
        let note = "# from an older version: build_tree may make another tree";
        chat.ok("show_metadata").iter().any(|line| line == note)
    };
    let mut chat = Chat::new();
    chat.ok(&format!("load_tree \"{old}\""));
    assert!(said(&mut chat));
    chat.ok("build_tree");
    assert!(!said(&mut chat));

    let dir = folder("old");
    let save = dir.join("save.gto").to_str().unwrap().to_string();
    for (unit, marked) in [(1.0, false), (1e6, true)] {
        let mut config = config();
        config.tree.starting_pot *= unit;
        config.tree.effective_stack *= unit;
        config.tree.old_chip_limit = Some(true);
        let engine = Solver::new(Arc::new(Spot::new(config).unwrap()));
        engine.save_small(&save, None).unwrap();
        chat.ok(&format!("load_tree \"{save}\""));
        assert_eq!(said(&mut chat), marked);
    }
    std::fs::remove_dir_all(dir).ok();
}
