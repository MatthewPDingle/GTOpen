//! A save says which values its play answers (`save::values`), and opens as an
//! old solve when GTOpen counts other ones now.
use std::sync::{Arc, OnceLock};

use super::{
    equity::{class_label, class_prob, EquityTable, NUM_CLASSES},
    *,
};

fn table() -> Arc<EquityTable> {
    static T: OnceLock<Arc<EquityTable>> = OnceLock::new();
    T.get_or_init(|| {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../cache/preflop_eq169.bin");
        let bytes = std::fs::read(path).unwrap();
        let samples = u32::from_le_bytes(bytes[..4].try_into().unwrap());
        Arc::new(EquityTable::load_or_build(path, samples))
    })
    .clone()
}

/// A tournament game with a shove, and a raise to 2.2 bb where `raise` is set.
fn game(stacks: &[f64], raise: bool, icm: serde_json::Value) -> PreflopSolver {
    let n = stacks.len();
    let mut posts = vec![0.0; n];
    (posts[n - 2], posts[n - 1]) = (0.5, 1.0);
    let cfg = serde_json::from_value(serde_json::json!({
        "positions": &["HJ", "CO", "BTN", "SB", "BB"][5 - n..],
        "posts": posts, "stack": stacks[0], "stacks": stacks, "bb_ante": 1.0,
        "open_raises": if raise { vec![2.2] } else { vec![] }, "raise_mults": [],
        "max_raises": 1, "add_allin": true, "limp": false, "realization": "raw",
        "card_removal": true, "folded_cards": true, "icm": icm
    }))
    .unwrap();
    let mut s = PreflopSolver::new(cfg, table()).unwrap();
    // Everyone plays the more of a hand the better it is, and the less of it the
    // later the seat. (With every hand played alike, side pots price the same
    // however they are counted.)
    let strength = |h| -> f32 {
        (0..NUM_CLASSES)
            .map(|j| class_prob(j) * table().eq(h, j))
            .sum()
    };
    for node in 0..s.nodes.len() {
        let (kinds, seat) = (&s.nodes[node].actions, s.nodes[node].actor as f32);
        if kinds.is_empty() {
            continue;
        }
        let share = |h: usize, k: usize| {
            let play = ((strength(h) - 0.3 - 0.03 * seat) * 2.5).clamp(0.0, 1.0);
            let fold = kinds.iter().position(|a| a.kind == "fold");
            match fold {
                Some(f) if f == k => 1.0 - play,
                Some(_) => play / (kinds.len() - 1) as f32,
                None => 1.0 / kinds.len() as f32,
            }
        };
        let sigma = (0..kinds.len() * NUM_CLASSES)
            .map(|i| share(i % NUM_CLASSES, i / NUM_CLASSES))
            .collect();
        s.lock_point_strategy(&s.path_to_node(node).unwrap(), sigma)
            .unwrap();
    }
    s
}

/// Games that between them use every part of what a tournament hand is worth,
/// and their `worth` in bb.
fn games() -> [(&'static str, PreflopSolver, &'static [f64]); 4] {
    let prizes = [100.0, 65.0, 20.0];
    let next_hands = serde_json::json!({"payouts": prizes, "hands_ahead": 3});
    let flops = serde_json::json!({"payouts": [50.0, 30.0, 20.0, 10.0], "stack_off": 0.4});
    let bounties = serde_json::json!({
        "payouts": prizes, "field_groups": [{"stack": 12.0, "count": 2}],
        "bounties": {"seats": [10.0, 20.0, 15.0], "elsewhere": 30.0, "paid": 0.5}
    });
    [
        (
            "the next hands of three players",
            game(&[3.0, 5.0, 8.0], false, next_hands.clone()),
            &[0.7046, -0.1817, -0.4089, -0.2927, 0.4715, -0.1366, -0.3638],
        ),
        (
            "the next hands of five players",
            game(&[4.0; 5], false, next_hands),
            &[
                3.7290, 2.4048, 2.2757, 2.1601, 0.5464, 0.4429, 0.3754, -0.3430, -1.0169,
            ],
        ),
        (
            "side pots and flops",
            game(&[20.0, 9.0, 4.0, 12.0], true, flops),
            &[
                4.2096, 0.7262, -0.3813, 0.3574, 0.1553, 0.0955, 0.1531, -0.4296,
            ],
        ),
        (
            "bounties and other tables",
            game(&[20.0, 4.0, 12.0], false, bounties),
            &[7.8030, -0.3852, -3.7224, -1.8189, 0.4204, 0.1433, -0.8997],
        ),
    ]
}

/// What the last seat makes with aces, KJo and 76s by staying in after everyone
/// before it went all-in, and with any hand by folding; then what each seat
/// makes. (The seats' sums alone do not show who wins a side pot with what.)
fn worth(s: &PreflopSolver) -> Vec<f64> {
    let (mut node, mut path) = (0, vec![]);
    let last = loop {
        let actions = &s.nodes[node].actions;
        if s.nodes[node].actor as usize == s.n - 1 {
            break actions;
        }
        path.push(actions.len() - 1);
        node = s.child(node, actions.len() - 1);
    };
    assert!(last[0].kind == "fold", "{last:?}");
    let v = s.action_values(&path).unwrap();
    let hands =
        ["AA", "KJo", "76s"].map(|l| (0..NUM_CLASSES).find(|&h| class_label(h) == l).unwrap());
    let stay = (last.len() - 1) * NUM_CLASSES;
    let mut out: Vec<f64> = hands.iter().map(|h| v[stay + h].unwrap() as f64).collect();
    out.push(v[hands[0]].unwrap() as f64);
    out.extend(s.evs());
    out
}

/// Fails when a tournament hand is worth something else than it was. The saves
/// of every version before then do not know it: see the message.
#[test]
fn a_change_of_what_hands_are_worth_gets_a_number() {
    for (name, s, expected) in games() {
        let found = worth(&s);
        let same = found.len() == expected.len()
            && found
                .iter()
                .zip(expected)
                .all(|(a, b)| (a - b).abs() < 2e-4);
        assert!(
            same,
            "{name}: hands are worth {found:.4?} now, not {expected:?}. If you meant that, raise the \
             number in `save::values` for the games you changed, so that older saves of them open \
             as an old solve. Then put the new amounts here."
        );
    }
}

/// The save of `s` at `path` without the number of its values, as GTOpen wrote
/// it before 1.148.2.
fn forget_values(path: &str) {
    let bytes = std::fs::read(path).unwrap();
    let text = br#","values":1"#;
    let at = bytes
        .windows(text.len())
        .position(|w| w == text)
        .expect("no number");
    std::fs::write(path, [&bytes[..at], &bytes[at + text.len()..]].concat()).unwrap();
}

#[test]
fn a_save_with_older_values_opens_as_an_old_solve() {
    let path = std::env::temp_dir().join(format!("gtopen-values-{}.gtop", std::process::id()));
    let path = path.to_str().unwrap();
    let icm = serde_json::json!({"payouts": [50.0, 30.0, 20.0]});
    let mut s = game(&[5.0, 4.0, 6.0], false, icm);
    s.clear_point_locks();
    (0..30).for_each(|_| s.iterate());
    let measured = |s: &PreflopSolver| {
        let (gaps, evs) = s.gaps_and_evs();
        Some(Measured {
            iteration: s.iteration,
            gap_total: gaps.iter().sum(),
            gaps,
            evs,
            target_gap: Some(0.005),
            stop_reason: "target_reached".into(),
        })
    };
    let open = || PreflopSolver::load_measured(path, table()).unwrap();
    let marks = |s: &PreflopSolver| (s.locks_moved(), s.old_values());

    // solved with today's values: as it was
    s.save_measured(path, measured(&s)).unwrap();
    let (same, kept) = open();
    assert_eq!((marks(&same), kept), ((false, false), measured(&s)));

    // with older ones: the same play, marked, without its accuracy
    forget_values(path);
    let (mut old, kept) = open();
    assert_eq!((marks(&old), kept), ((true, true), None));
    assert_eq!(old.average_strategy(0), s.average_strategy(0));

    // and still so when it is saved again before it is solved
    old.save_game(path).unwrap();
    assert_eq!(marks(&open().0), (true, true));

    // in hero mode the table stays an old solve after the hero's own
    let mut hero = open().0;
    hero.set_hero(Some(0)).unwrap();
    hero.iterate();
    assert_eq!(marks(&hero), (false, true));
    hero.save_game(path).unwrap();
    hero.set_hero(None).unwrap();
    assert_eq!(marks(&hero), (true, true));
    let mut back = open().0;
    back.set_hero(None).unwrap();
    assert_eq!(marks(&back), (true, true));

    // solving clears it, and a lock after that is only a lock
    assert!(old.restart_after_locks().is_some());
    old.iterate();
    assert_eq!(marks(&old), (false, false));
    old.lock_point_strategy(&[], old.average_strategy(0))
        .unwrap();
    assert_eq!(marks(&old), (true, false));
    old.iterate();
    old.save_game(path).unwrap();
    assert_eq!(marks(&open().0), (false, false));
    std::fs::remove_file(path).ok();
}
