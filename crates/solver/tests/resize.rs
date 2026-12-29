//! Other bet sizes at one decision (`solver::resize`): the branch is the same
//! game as the whole tree from there on, and solving it again with the sizes
//! it already had gives the full solve's EV and play.
use std::sync::Arc;

#[path = "resize/three.rs"]
mod three;

use solver::{
    parse_sizes,
    query::{HandEdit, LockMode, PostflopStats},
    resize::{Branch, Resized, Worth},
    tree::{KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, SENTINEL},
    PathStep, Solver, Spot, SpotConfig, Storage,
};

fn act(index: usize) -> PathStep {
    PathStep::Action { index }
}
fn card(c: &str) -> PathStep {
    PathStep::Card { card: c.into() }
}

fn config(tree_extra: &str) -> SpotConfig {
    serde_json::from_str(&format!(
        r#"{{"board":"Ks8s4d2c",
        "range_oop":"QQ-99,AQs,KQs,JTs,T9s,AQo,88:0.5",
        "range_ip":"AA-TT,AKs,KQs,QJs,76s,AKo,A5s:0.4",
        "tree":{{"starting_pot":20.0,"effective_stack":90.0,
            "oop":[{{}},{{"bet":[{{"PotPct":66.0}}],"raise":[{{"PotPct":60.0}}]}},
                {{"bet":[{{"PotPct":50.0}}],"raise":[{{"PrevMult":3.0}}],"donk":[{{"PotPct":25.0}}]}}],
            "ip":[{{}},{{"bet":[{{"PotPct":50.0}},{{"PotPct":120.0}}],"raise":[{{"PotPct":60.0}}]}},
                {{"bet":[{{"PotPct":66.0}}],"raise":["AllIn"]}}]{tree_extra}}}}}"#
    ))
    .unwrap()
}

/// A tournament with one more player left.
const PRIZES: &str = r#","icm":{"payouts":[50,30,20],"others":[60.0]}"#;
/// The same with half of each bounty paid out; OOP has the shorter stack.
const BOUNTIES: &str = r#","icm":{"payouts":[50,30,20],"behind":[90.0,140.0],"others":[60.0],
    "bounties":{"seats":[12.0,20.0],"elsewhere":9.0,"paid":0.5}}"#;
/// Money of a side game that goes to who wins the pot, not the same for both.
const SIDE: &str = r#","side_gains":[[4.0,-1.0],[-2.0,0.5]]"#;
/// Every other player pays a winner with 7-2, those who folded too.
const SEVEN_DEUCE: &str = r#","seven_deuce":{"gain":10.0,"pay":4.0}"#;

/// `config` where both players can hold 7-2.
fn with_72(tree_extra: &str) -> SpotConfig {
    let mut c = config(tree_extra);
    c.range_oop += ",72o:0.5";
    c.range_ip += ",72o:0.4,72s";
    c
}

fn solved(config: SpotConfig, target: f64) -> Solver {
    let pot = config.tree.starting_pot;
    let mut s = Solver::new(Arc::new(Spot::new(config).unwrap()));
    while s.iteration < 6000 {
        for _ in 0..25 {
            s.iterate();
        }
        if s.exploitability() / pot * 100.0 <= target {
            break;
        }
    }
    s.ensure_symmetric();
    s
}

fn again(branch: &Arc<Branch>, sizes: Option<&str>, target: f64) -> Resized {
    let sizes = sizes.map(|t| parse_sizes(t).unwrap());
    let spot = branch.spot(sizes.as_deref(), None).unwrap();
    let mut r = branch.solver(spot, Storage::F32);
    while r.solver.iteration < 6000 {
        for _ in 0..25 {
            r.solver.iterate();
        }
        if r.gap() / branch.pot * 100.0 <= target {
            break;
        }
    }
    r.solver.ensure_symmetric();
    r
}

/// What the solve makes of the decision.
fn before(s: &Solver, branch: &Branch) -> Worth {
    branch.worth(|p, best| branch.value(s, p, best)).unwrap()
}

/// Both spots node by node, from `a` in one and `b` in the other: the tree,
/// and what each player gets at the end of a line.
fn same_below(whole: &Spot, a: u32, part: &Spot, b: u32, seen: &mut usize) {
    let (big, small) = (&whole.tree, &part.tree);
    let (x, y) = (&big.nodes[a as usize], &small.nodes[b as usize]);
    *seen += 1;
    assert_eq!((x.kind, x.player, x.street), (y.kind, y.player, y.street));
    assert_eq!(x.num_children, y.num_children);
    for (p, q) in [
        (x.put[0], y.put[0]),
        (x.put[1], y.put[1]),
        (x.t_win, y.t_win),
        (x.t_lose, y.t_lose),
        (x.t_tie, y.t_tie),
    ] {
        assert!((p - q).abs() < 1e-9, "{x:?}\n{y:?}");
    }
    for p in 0..2 {
        match x.kind {
            KIND_TERM_FOLD => assert_eq!(whole.fold_payoff(a, x, p), part.fold_payoff(b, y, p)),
            KIND_TERM_SHOWDOWN => assert_eq!(
                whole.showdown_payoffs(a, x, p),
                part.showdown_payoffs(b, y, p)
            ),
            _ => {}
        }
    }
    let n = x.num_children as usize;
    let (i, j) = (x.children_start as usize, y.children_start as usize);
    if x.kind == KIND_ACTION {
        let (i, j) = (x.actions_start as usize, y.actions_start as usize);
        assert_eq!(big.actions[i..i + n], small.actions[j..j + n]);
    }
    for c in 0..n {
        let (u, v) = (big.children[i + c], small.children[j + c]);
        if v == SENTINEL {
            continue; // a card that is on the board by now
        }
        same_below(whole, u, part, v, seen);
    }
}

#[test]
fn the_branch_is_the_same_game_from_every_decision() {
    for extra in [
        "",
        r#","add_allin":true,"rake_pct":0.05,"rake_cap":3.0"#,
        r#","max_raises":1,"allin_threshold":0.5"#,
        r#","carry_aggressor_through_checks":true"#,
        PRIZES,
        BOUNTIES,
        SIDE,
        SEVEN_DEUCE,
    ] {
        let mut s = Solver::new(Arc::new(Spot::new(config(extra)).unwrap()));
        s.iterate();
        s.ensure_symmetric();
        // every decision of the turn, and of two rivers
        let mut todo: Vec<Vec<PathStep>> = vec![vec![]];
        let (mut decisions, mut compared) = (0, 0);
        while let Some(path) = todo.pop() {
            let node = s.walk_path(&path).unwrap().node_idx;
            let tree = &s.spot.tree;
            let n = &tree.nodes[node as usize];
            let step = |st: PathStep| path.iter().cloned().chain([st]).collect::<Vec<_>>();
            if n.kind == KIND_CHANCE {
                todo.push(step(card("Td")));
                todo.push(step(card("As")));
            }
            if n.kind != KIND_ACTION {
                continue;
            }
            todo.extend((0..n.num_children as usize).map(|a| step(act(a))));
            let Ok(branch) = s.branch_at(&path) else {
                continue; // no hands that can be held together
            };
            let spot = branch.spot(None, None).unwrap();
            same_below(&s.spot, node, &spot, 0, &mut compared);
            decisions += 1;
        }
        assert!(decisions > 60 && compared > 5000, "{decisions} {compared}");
    }
}

/// The geometric size and the limited all-in, which look at the street, the
/// pot and what is behind, come out the same after a decision as in the whole
/// tree, and each can take the place of its sizes.
#[test]
fn sizes_worked_out_from_the_pot_are_the_same_in_a_branch() {
    let mut c = config("");
    for player in [&mut c.tree.oop, &mut c.tree.ip] {
        for street in player.iter_mut() {
            street.bet = parse_sizes("e 2e a300").unwrap();
            street.raise = parse_sizes("e e80").unwrap();
        }
    }
    let mut s = Solver::new(Arc::new(Spot::new(c).unwrap()));
    s.iterate();
    s.ensure_symmetric();
    let mut compared = 0;
    for path in [
        vec![],
        vec![act(1)],
        vec![act(0), act(1)],
        vec![act(0), act(0), card("Td")],
        vec![act(0), act(0), card("Td"), act(0)],
    ] {
        let node = s.walk_path(&path).unwrap().node_idx;
        let branch = s.branch_at(&path).unwrap();
        let spot = branch.spot(None, None).unwrap();
        same_below(&s.spot, node, &spot, 0, &mut compared);
    }
    assert!(compared > 500, "{compared}");
    let branch = s.branch_at(&[]).unwrap();
    // 20 in the pot and 90 behind on the turn: twice the same share, 108%
    for (typed, ok) in [("e", true), ("a500", true), ("4e", false)] {
        let sizes = parse_sizes(typed);
        let built = sizes.and_then(|l| branch.spot(Some(&l), None));
        assert_eq!(built.is_ok(), ok, "{typed}");
    }
}

/// The range's average of what each hand is worth, and how often it takes
/// each action.
fn range_of(view: &solver::NodeView, p: usize) -> (f64, Vec<f64>) {
    let (mut ev, mut w, mut all) = (0.0, 0.0, 0.0);
    let mut freqs = vec![0f64; view.actions.len()];
    for h in &view.players[p].hands {
        let m = h.reach as f64 * h.valid as f64;
        if let (Some(e), true) = (h.ev, m > 0.0) {
            ev += e as f64 * m;
            w += m;
        }
        all += h.reach as f64;
        for (f, s) in freqs.iter_mut().zip(h.strategy.iter().flatten()) {
            *f += *s as f64 * h.reach as f64;
        }
    }
    (ev / w, freqs.iter().map(|f| f / all).collect())
}

#[test]
fn the_same_sizes_give_the_full_solves_answer() {
    // the largest differences seen: range EV (of the pot), an action's share
    let mut most = (0f64, 0f64);
    let mut rare = Vec::new();
    for (config, name) in [
        (config(""), "chips"),
        (config(r#","rake_pct":0.05,"rake_cap":2.0"#), "raked"),
        (config(PRIZES), "prizes"),
        (config(BOUNTIES), "bounties"),
        (config(SIDE), "side game"),
        (with_72(SEVEN_DEUCE), "seven-deuce"),
    ] {
        let s = solved(config, 0.01);
        let lines = [
            vec![],
            vec![act(0), act(1)],
            vec![act(0), act(1), act(1), card("9h"), act(0)],
            vec![act(0)],
            vec![act(0), act(1), act(1), card("Td")],
        ];
        let some = if name == "chips" { 5 } else { 3 };
        for path in lines.into_iter().take(some) {
            if s.rare_step(&path).unwrap().is_some() {
                rare.push(format!("{name} {path:?}"));
                continue;
            }
            let branch = Arc::new(s.branch_at(&path).unwrap());
            let r = again(&branch, None, 0.01);
            let (was, worth) = (before(&s, &branch), r.worth().unwrap());
            assert!((worth.gap - r.gap()).abs() < 1e-4 * branch.pot);
            let (before, after) = (s.node_view(&path).unwrap(), r.view(&[]).unwrap());
            let p = branch.player as usize;
            for q in 0..2 {
                let (full, own) = (range_of(&before, q).0, range_of(&after, q).0);
                let near = 0.001 * branch.pot;
                most.0 = most.0.max((full - own).abs() / branch.pot);
                assert!(
                    (full - own).abs() < near,
                    "{name} {path:?} {q}: {full} {own}"
                );
                assert!((was.ev[q] - full).abs() < 1e-3 * branch.pot);
                assert!((worth.ev[q] - own).abs() < 1e-3 * branch.pot);
            }
            let (full, own) = (range_of(&before, p).1, range_of(&after, p).1);
            for (a, b) in full.iter().zip(&own) {
                most.1 = most.1.max((a - b).abs());
                assert!((a - b).abs() < 0.02, "{name} {path:?}: {full:?} {own:?}");
            }
            // hand by hand, where the hand gets here
            let mut seen = 0;
            for h in &after.players[p].hands {
                let was = before.players[p].hands.iter().find(|x| x.combo == h.combo);
                let was = was.unwrap();
                assert!((h.reach - was.reach).abs() < 1e-5 && h.weight == was.weight);
                assert!((h.valid - was.valid).abs() < 1e-2);
                if h.reach < 0.05 {
                    continue;
                }
                let gap = (h.ev.unwrap() - was.ev.unwrap()).abs() as f64;
                assert!(
                    gap < 0.03 * branch.pot,
                    "{name} {path:?} {}: {gap}",
                    h.combo
                );
                seen += 1;
            }
            assert!(seen > 5, "{path:?}");
            // the line on top is the whole one
            assert_eq!(after.history.len(), path.len() + 1);
            assert_eq!(after.board, before.board);
            assert_eq!((after.pot, after.put), (before.pot, before.put));
        }
    }
    println!(
        "largest difference: EV {:.5} of the pot, share {:.4}; left out: {rare:#?}",
        most.0, most.1
    );
}

/// A save keeps how often each hand does what, and a comparison reads no more
/// of the solve.
#[test]
fn an_opened_save_compares_like_the_solve() {
    let s = solved(config(""), 0.05);
    let file = std::env::temp_dir().join(format!("gto_resize_{}.gto", std::process::id()));
    let file = file.to_str().unwrap();
    s.save_small(file, None).unwrap();
    let mut opened = Solver::load(file).unwrap();
    std::fs::remove_file(file).unwrap();
    opened.ensure_symmetric();
    for path in [vec![], vec![act(0), act(1)]] {
        let [a, b] = [&s, &opened].map(|s| {
            assert!(s.rare_step(&path).unwrap().is_none());
            let branch = Arc::new(s.branch_at(&path).unwrap());
            let r = again(&branch, Some("75"), 0.05);
            [before(s, &branch), r.worth().unwrap()]
        });
        for (a, b) in a.iter().zip(&b) {
            for p in 0..2 {
                let off = (a.ev[p] - b.ev[p]).abs();
                assert!(off < 0.002 * 20.0, "{path:?} {p}: {a:?} {b:?}");
            }
        }
    }
}

/// Behind a step the solve hardly ever takes, its own play is rough. The gap
/// measured there says so, and covers what a new solve makes of it. (The app
/// refuses such a line.)
#[test]
fn the_gap_covers_a_line_that_is_hardly_played() {
    let s = solved(config(""), 0.02);
    let path = [act(0), act(0), card("Td")];
    assert!(s.rare_step(&path).unwrap().is_some());
    let branch = Arc::new(s.branch_at(&path).unwrap());
    let r = again(&branch, None, 0.02);
    let (was, now) = (before(&s, &branch), r.worth().unwrap());
    assert!(was.gap > 5.0 * now.gap, "{was:?} {now:?}");
    for p in 0..2 {
        assert!((was.ev[p] - now.ev[p]).abs() <= 2.0 * (was.gap + now.gap));
    }
}

#[test]
fn other_sizes_change_that_decision_only_and_leave_the_solve_alone() {
    let s = solved(config(""), 0.3);
    let path = [act(0)];
    let before = serde_json::to_string(&s.node_view(&path).unwrap()).unwrap();
    let branch = Arc::new(s.branch_at(&path).unwrap());
    let r = again(&branch, Some("33 75 a"), 0.3);
    let v = r.view(&[]).unwrap();
    let labels: Vec<&str> = v.actions.iter().map(|a| a.label.as_str()).collect();
    assert_eq!(
        labels,
        ["Check", "Bet 6.60 (33%)", "Bet 15 (75%)", "All-in 90"]
    );
    // OOP's raises over it are Setup's own, and so are the river's bets
    let raise = r.view(&[act(2)]).unwrap();
    assert_eq!(raise.actions.len(), 3);
    assert_eq!(raise.actions[2].label, "Raise 45"); // 15 + 60% of 50
    let river = r.view(&[act(0), card("Td")]).unwrap();
    assert_eq!(river.actions[1].label, "Bet 10 (50%)");
    assert_eq!(river.history.len(), 4);
    // a menu with a size on top cannot do worse, beyond the solves' accuracy
    let one = again(&branch, Some("75"), 0.05).worth().unwrap();
    let two = again(&branch, Some("33 75"), 0.05).worth().unwrap();
    assert!(two.ev[1] >= one.ev[1] - one.gap - two.gap - 1e-3);
    let after = serde_json::to_string(&s.node_view(&path).unwrap()).unwrap();
    assert!(before == after, "the solve is only read");
}

/// Setup can add an all-in to every decision. A menu is what was typed, so it
/// has none; the decisions after it keep theirs.
#[test]
fn a_menu_holds_the_typed_sizes_only() {
    let mut s = Solver::new(Arc::new(Spot::new(config(r#","add_allin":true"#)).unwrap()));
    s.iterate();
    s.ensure_symmetric();
    let actions = |spot: &Spot, node: u32| {
        let n = &spot.tree.nodes[node as usize];
        let from = n.actions_start as usize;
        format!(
            "{:.1?}",
            &spot.tree.actions[from..from + n.num_children as usize]
        )
    };
    for (path, typed, own, menu) in [
        (
            vec![],
            "33",
            "[Check, Bet(13.2), Bet(90.0)]",
            "[Check, Bet(6.6)]",
        ),
        (
            vec![act(1)],
            "3x",
            "[Fold, Call(13.2), Raise(41.0), Raise(90.0)]",
            "[Fold, Call(13.2), Raise(39.6)]",
        ),
    ] {
        let branch = s.branch_at(&path).unwrap();
        assert_eq!(actions(&s.spot, s.walk_path(&path).unwrap().node_idx), own);
        let sizes = parse_sizes(typed).unwrap();
        let spot = branch.spot(Some(&sizes), None).unwrap();
        assert_eq!(actions(&spot, 0), menu);
        let root = &spot.tree.nodes[0];
        let bet = spot.tree.children[(root.children_start + root.num_children as u32 - 1) as usize];
        assert!(actions(&spot, bet).ends_with("Raise(90.0)]"));
    }
}

/// A few more rounds, with the locks as they are now.
fn go_on(s: &mut Solver) {
    for _ in 0..10 {
        s.iterate();
    }
    s.ensure_symmetric();
}

/// Why the decision at `path` cannot be solved again.
fn refused(s: &Solver, path: &[PathStep]) -> String {
    s.branch_at(path).err().unwrap()
}

#[test]
fn locks_follow_actions_and_hands_including_the_suit_representative() {
    // hearts and diamonds are alike here: a lock on one river card counts for
    // the other
    let mut c = config("");
    c.board = "Ks8s4s2c".into();
    let mut s = solved(c, 0.5);
    let freqs = vec![0.5, 0.5];
    s.lock_node(&[], LockMode::Range { freqs }, "OOP".into())
        .unwrap();
    // not solved with it yet: OOP gets here with the locked hands and IP
    // plays on as if they were the old ones
    let e = refused(&s, &[act(0)]);
    assert!(e.contains("Solve again first"), "{e}");
    go_on(&mut s);
    // before the decision: it is in the ranges that get there
    assert!(s.branch_at(&[act(0)]).is_ok());
    let root = Arc::new(s.branch_at(&[]).unwrap());
    assert!(root
        .takes(&parse_sizes("50").unwrap())
        .unwrap_err()
        .contains("locked"));
    let same = again(&root, Some("66"), 1.0);
    assert_eq!(s.locks[&0], same.solver.locks[&0]);
    s.clear_locks();
    // after it
    let river = |c| [act(0), act(0), card(c)];
    s.lock_node(&river("Td"), LockMode::Freeze, "river".into())
        .unwrap();
    go_on(&mut s);
    for path in [&[act(0)][..], &river("Td"), &river("Th")] {
        let branch = Arc::new(s.branch_at(path).unwrap());
        let r = again(&branch, None, 1.0);
        let suffix = if path.len() == 1 {
            vec![act(0), card("Th")]
        } else {
            vec![]
        };
        let v = r.view(&suffix).unwrap();
        let full = s.node_view(&[path, &suffix].concat()).unwrap();
        assert!(!r.solver.locks.is_empty());
        for h in &v.players[0].hands {
            let old = full.players[0]
                .hands
                .iter()
                .find(|f| f.combo == h.combo)
                .unwrap();
            assert_eq!(h.strategy, old.strategy, "{path:?} {}", h.combo);
        }
    }
    for path in [&[act(1)][..], &river("9d"), &river("Tc")] {
        assert!(s.branch_at(path).is_ok(), "not on that line: {path:?}");
    }
}

#[test]
fn distinct_river_locks_do_not_merge_on_a_symmetric_board() {
    let mut c = config("");
    c.board = "Ks8s4s2c".into();
    let mut s = Solver::new(Arc::new(Spot::new(c).unwrap()));
    s.use_isomorphism = false;
    s.iterate();
    let river = |c| [act(0), act(0), card(c)];
    s.lock_node(&river("Th"), LockMode::Freeze, "heart".into())
        .unwrap();
    s.iterate();
    let b = Arc::new(s.branch_at(&[]).unwrap());
    let r = b.solver(b.spot(None, None).unwrap(), Storage::F32);
    assert!(r.view(&river("Th")).unwrap().locked);
    assert!(!r.view(&river("Td")).unwrap().locked);
    let b = s.branch_at(&river("tH")).unwrap();
    assert!(b
        .takes(&parse_sizes("25").unwrap())
        .unwrap_err()
        .contains("locked"));
}

#[test]
fn a_lock_after_a_bet_follows_the_amount_not_the_index() {
    let mut c = config("");
    c.board += "7h";
    let mut s = solved(c, 0.3);
    let at = [act(1)];
    s.lock_node(
        &at,
        LockMode::Range {
            freqs: vec![0.3, 0.6, 0.1],
        },
        "reply".into(),
    )
    .unwrap();
    go_on(&mut s);
    let b = Arc::new(s.branch_at(&[]).unwrap());
    assert!(b
        .takes(&parse_sizes("33").unwrap())
        .unwrap_err()
        .contains("missing"));
    let r = again(&b, Some("33 50"), 0.3);
    let old = s.walk_path(&at).unwrap().node_idx;
    let new = r.solver.walk_path(&[act(2)]).unwrap().node_idx;
    assert_eq!(r.solver.locks.len(), 1);
    assert_eq!(r.solver.locks[&new], s.locks[&old]);
    assert_eq!(r.solver.lock_labels[&new], "reply");
    assert!(!r.view(&[act(1)]).unwrap().locked);
    assert!(r.view(&[act(2)]).unwrap().locked);
}

#[test]
fn a_lock_on_one_rare_combo_keeps_its_exact_mix() {
    let mut c = config("");
    c.board += "7h";
    c.range_ip += ",AcQc:0.000001";
    let mut s = solved(c, 0.3);
    let freqs = vec![0.125, 0.625, 0.25];
    let edit = HandEdit {
        combo: "AcQc".into(),
        freqs: freqs.clone(),
    };
    s.lock_node(
        &[act(1)],
        LockMode::Hands { edits: vec![edit] },
        "ace".into(),
    )
    .unwrap();
    go_on(&mut s);
    let b = Arc::new(s.branch_at(&[]).unwrap());
    let r = again(&b, Some("25 50"), 0.3);
    let view = r.view(&[act(2)]).unwrap();
    let h = view.players[1]
        .hands
        .iter()
        .find(|h| h.combo == "AcQc" || h.combo == "QcAc")
        .unwrap();
    assert!(h.reach > 0. && h.reach < 1e-5);
    assert_eq!(h.strategy.as_ref(), Some(&freqs));
}

fn model() -> PostflopStats {
    serde_json::from_str(
        r#"{"cbet":[80,60,40],"fold_to_bet":[65,60,50],"raise_bet":12,"donk":10,"stab":27}"#,
    )
    .unwrap()
}

fn with_read(s: &Solver, path: &[PathStep], menu: &str) -> Resized {
    let branch = Arc::new(s.branch_at(path).unwrap());
    let mut r = again(&branch, Some(menu), 0.15);
    assert!(r.apply_model().unwrap());
    go_on(&mut r.solver);
    r
}

#[test]
fn the_read_answers_the_new_prices_with_the_same_trust_and_initiative() {
    let mut c = config("");
    c.board += "7h";
    let mut s = solved(c, 0.1);
    s.lock_profile(1, &model(), Some(0)).unwrap();
    for trust in [None, Some(0.5)] {
        s.set_trust(trust).unwrap();
        go_on(&mut s);
        let was = s.locks.clone();
        let r = with_read(&s, &[], "25 100");
        assert_eq!(r.solver.trust(), trust);
        let label = |i| {
            let n = r.solver.walk_path(&[act(i)]).unwrap().node_idx;
            &r.solver.lock_labels[&n]
        };
        // At half the usual bet the odds of a fold halve, and raises
        // stay at 12 / 50 of continuations. At twice it they double.
        assert_eq!(label(1), "profile: river fold 33% / raise 16%");
        assert_eq!(label(2), "profile: river fold 67% / raise 8%");
        let check = with_read(&s, &[act(0)], "60");
        assert_eq!(check.solver.lock_labels[&0], "profile: river stab 27%");
        let facing = with_read(&s, &[act(1)], "3x");
        assert_eq!(
            facing.solver.lock_labels[&0],
            "profile: river fold 50% / raise 12%"
        );
        assert_eq!(s.locks, was);
        let w = r.worth().unwrap();
        assert!(w.gap.is_finite());
        if let Some(tr) = s.rnr_active() {
            let mut r = r;
            let pot = r.solver.spot.tree.config.starting_pot;
            while r.solver.iteration < 6000 && r.gap() / pot * 100.0 > 0.15 {
                for _ in 0..25 {
                    r.solver.iterate();
                }
            }
            r.solver.ensure_symmetric();
            let w = r.worth().unwrap();
            assert!(
                w.gap / pot * 100.0 < 0.2,
                "partial-trust gap must reflect convergence, not hedge cost: {:?}",
                w
            );
            assert!(
                (w.gap - r.gap()).abs() < 1e-6,
                "resized worth.gap ({}) must match trust exploitability ({})",
                w.gap,
                r.gap()
            );
            let b = s.branch_at(&[]).unwrap();
            let bg = b.rnr_gap(&s, &tr).unwrap();
            let se = s.exploitability();
            assert!(
                (bg - se).abs() < 1e-6,
                "parent branch rnr_gap ({bg}) must match trust exploitability ({se})"
            );
        }
    }
}

#[test]
fn a_model_remembers_who_bet_on_the_previous_street() {
    let mut s = solved(config(""), 0.5);
    s.lock_profile(0, &model(), Some(1)).unwrap();
    go_on(&mut s);
    for (path, label) in [
        (vec![act(1), act(1), card("7h")], "profile: river c-bet 40%"),
        (
            vec![act(0), act(1), act(1), card("7h")],
            "profile: river lead 10%",
        ),
        (vec![act(0), act(0), card("7h")], "profile: river stab 27%"),
    ] {
        let r = with_read(&s, &path, "25 75");
        assert_eq!(r.solver.lock_labels[&0], label);
    }
}

#[test]
fn a_manual_lock_overrides_the_model_and_the_read_survives_undo_and_save() {
    let mut c = config("");
    c.board += "7h";
    let mut s = solved(c, 0.1);
    s.lock_node(&[act(1)], LockMode::Freeze, "manual".into())
        .unwrap();
    s.record_lock_edit(|s| {
        s.lock_profile(1, &model(), Some(0))?;
        Ok(((), "model".into()))
    })
    .unwrap();
    let _ = s.undo_lock_edit().unwrap();
    go_on(&mut s);
    assert!(!s.branch_at(&[]).unwrap().has_model());
    let _ = s.redo_lock_edit().unwrap();
    go_on(&mut s);
    let r = with_read(&s, &[], "25 50");
    let idx = r.solver.walk_path(&[act(2)]).unwrap().node_idx;
    assert_eq!(r.solver.lock_labels[&idx], "manual");
    assert_eq!(
        r.solver.locks[&idx],
        s.locks[&s.walk_path(&[act(1)]).unwrap().node_idx]
    );
    let file = std::env::temp_dir().join(format!("resize_model_{}.gto", std::process::id()));
    let file = file.to_str().unwrap();
    s.save_small(file, None).unwrap();
    let opened = Solver::load(file).unwrap();
    let after = with_read(&opened, &[], "25 50");
    assert_eq!(r.solver.lock_labels, after.solver.lock_labels);
    let saved = std::fs::read(file).unwrap();
    opened.save_small(file, None).unwrap();
    assert!(std::fs::read(file).unwrap() == saved);
    // Older small saves have the locks but not the parameters for new prices.
    let mut parts = saved.splitn(3, |&b| b == b'\n');
    let magic = parts.next().unwrap();
    let mut header: serde_json::Value = serde_json::from_slice(parts.next().unwrap()).unwrap();
    header.as_object_mut().unwrap().remove("model").unwrap();
    std::fs::write(
        file,
        [
            magic,
            b"\n",
            header.to_string().as_bytes(),
            b"\n",
            parts.next().unwrap(),
        ]
        .concat(),
    )
    .unwrap();
    let old = Solver::load(file).unwrap();
    std::fs::remove_file(file).unwrap();
    assert_eq!(old.locks, opened.locks);
    assert!(refused(&old, &[]).contains("Apply the player model"));
}

#[test]
fn an_unfinished_lock_is_still_refused() {
    let mut s = solved(config(""), 0.5);
    s.add_fit(&[act(0)], &[0.5, 0.25, 0.25], "IP".into())
        .unwrap();
    go_on(&mut s);
    let e = refused(&s, &[]);
    assert!(e.contains("Least exploitable"), "{e}");
}

#[test]
fn what_cannot_be_done_is_said() {
    let sizes = |text| parse_sizes(text).unwrap();
    let s = solved(config(r#","max_raises":1"#), 1.0);
    // a card is next
    let e = refused(&s, &[act(0), act(0)]);
    assert!(e.contains("Nobody acts"), "{e}");
    // the one raise is made: no other raise size to try
    let b = s.branch_at(&[act(0), act(1), act(2)]).unwrap();
    let e = b.spot(Some(&sizes("50")), None).err().unwrap();
    assert!(e.contains("no bet or raise"), "{e}");
    let b = s.branch_at(&[]).unwrap();
    assert!(b.spot(Some(&sizes("50")), Some(20)).is_err());
    // three times what? Beside a size that is a bet it would just be missing
    for text in ["3x", "75 3x"] {
        let e = b.spot(Some(&sizes(text)), None).err().unwrap();
        assert!(e.contains("raises a bet"), "{text}: {e}");
    }
    let facing = s.branch_at(&[act(0), act(1)]).unwrap();
    for text in ["3x", "75 3x", "1", "a"] {
        assert_eq!(facing.takes(&sizes(text)), Ok(()), "{text}");
    }
}
