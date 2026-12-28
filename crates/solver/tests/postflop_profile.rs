//! Postflop player profiles: HUD stats compile into Range-style locks over
//! the villain's whole tree (equilibrium distortion, never hand-blind).

use std::sync::Arc;

use solver::{
    game::Dealt,
    query::{PathStep, PostflopStats},
    tree::{parse_sizes, StreetSizing, TreeConfig},
    LockMode, Solver, Spot, SpotConfig,
};

fn sizing(bet: &str, raise: &str) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    }
}

/// Small but full three-street spot: OOP checks or bets 50%, IP c-bets 50%,
/// one raise size on the flop so raise-facing nodes exist.
fn spot() -> Spot {
    let s = |_p: usize| [sizing("50", "100"), sizing("50", ""), sizing("50", "")];
    Spot::new(SpotConfig {
        board: "Qs7h2d".to_string(),
        range_oop: "AA,KK,QQ,99,77,55,AQs,KQs,QJs,T9s,87s,AQo,KQo,A5s".to_string(),
        range_ip: "AA,KK,QQ,JJ,TT,88,66,AKs,AQs,KQs,JTs,98s,76s,AKo,AJo".to_string(),
        tree: TreeConfig {
            starting_pot: 10.0,
            effective_stack: 40.0,
            oop: s(0),
            ip: s(1),
            ..Default::default()
        },
    })
    .unwrap()
}

fn solve(iters: usize) -> Solver {
    let mut solver = Solver::new(Arc::new(spot()));
    for _ in 0..iters {
        solver.iterate();
    }
    solver
}

fn stats() -> PostflopStats {
    PostflopStats {
        contextual_betting: None,
        cbet: [80.0, 60.0, 40.0],
        fold_to_bet: [65.0, 60.0, 55.0],
        fold_to_pot: None,
        raise_bet: 8.0,
        donk: 10.0,
        bet_size: "min".into(),
        lead: None,
        stab: None,
        bet_pct: None,
    }
}

#[test]
fn contextual_profile_uses_matching_evidence_and_preserves_manual_locks() {
    use solver::query::{BettingKind, ContextualBetCell, ContextualBetting, PostflopPotType};
    let mut s = solve(15);
    let mut profile = stats();
    profile.donk = 99.0; // Must never become the fallback for a contextual profile.
    profile.contextual_betting = Some(ContextualBetting {
        version: 1,
        source: "fixture".into(),
        cells: vec![ContextualBetCell {
            street: 0,
            kind: BettingKind::Donk,
            pot_type: PostflopPotType::ThreeBetPlus,
            opportunities: 1000,
            bets: 100,
        }],
    });
    let base = s.node_view(&[]).unwrap().players[0]
        .hands
        .iter()
        .map(|h| h.strategy.clone())
        .collect::<Vec<_>>();
    let missing = s.lock_profile(0, &profile, Some(1)).unwrap();
    assert_eq!(missing.root_evidence.unwrap().opportunities, 0);
    let after = s.node_view(&[]).unwrap().players[0]
        .hands
        .iter()
        .map(|h| h.strategy.clone())
        .collect::<Vec<_>>();
    assert_eq!(
        base, after,
        "missing pot context must leave each hand unchanged"
    );
    let summary = s
        .lock_profile_context(0, &profile, Some(1), Some(PostflopPotType::ThreeBetPlus))
        .unwrap();
    let ev = summary.root_evidence.unwrap();
    assert_eq!(ev.kind, "donk");
    assert_eq!(ev.opportunities, 1000);
    assert!((ev.observed.unwrap() - 10.0).abs() < 1e-5);
    assert!((ev.achieved - ev.target).abs() < 0.01);
    s.lock_node(&[], LockMode::Freeze, "my read".into())
        .unwrap();
    let locked = s.node_view(&[]).unwrap().players[0]
        .hands
        .iter()
        .map(|h| h.strategy.clone())
        .collect::<Vec<_>>();
    let summary = s
        .lock_profile_context(0, &profile, Some(1), Some(PostflopPotType::ThreeBetPlus))
        .unwrap();
    assert!(summary.root_evidence.is_none());
    let after = s.node_view(&[]).unwrap().players[0]
        .hands
        .iter()
        .map(|h| h.strategy.clone())
        .collect::<Vec<_>>();
    assert_eq!(locked, after);
    profile.contextual_betting.as_mut().unwrap().version = 99;
    let labels = s.list_locks();
    assert!(s.lock_profile(0, &profile, Some(1)).is_err());
    assert_eq!(
        labels,
        s.list_locks(),
        "bad evidence must fail before clearing any locks"
    );
}

/// Reach-weighted aggregate frequency of the given action kind at the node
/// reached by `path`, for that node's actor.
fn agg_freq(s: &Solver, path: &[PathStep], kind: &str) -> f64 {
    let view = s.node_view(path).unwrap();
    let p = view.player.expect("action node") as usize;
    let (mut num, mut den) = (0f64, 0f64);
    for h in &view.players[p].hands {
        let strat = h.strategy.as_ref().expect("actor node has strategies");
        den += h.reach as f64;
        for (a, f) in strat.iter().enumerate() {
            if view.actions[a].kind == kind {
                num += h.reach as f64 * *f as f64;
            }
        }
    }
    num / den.max(1e-12)
}

#[test]
fn profile_locks_hit_targets_and_expose_the_fish() {
    let mut s = solve(600);

    // hero (OOP) max-exploit EV against the EQUILIBRIUM villain
    let w_ip: Vec<f32> = s.spot.weights[1].clone();
    let w_oop: Vec<f32> = s.spot.weights[0].clone();
    let br0 = s.traverse_br(0, 0, &w_ip, Dealt::default());
    let base_ev: f64 = w_oop
        .iter()
        .zip(&br0)
        .map(|(&w, &v)| w as f64 * v as f64)
        .sum();

    // manual point-lock first: it must survive profile application
    s.lock_node(
        &[PathStep::Action { index: 0 }],
        LockMode::Freeze,
        "my read".into(),
    )
    .unwrap();

    let summary = s.lock_profile(1, &stats(), Some(1)).unwrap();
    assert!(
        summary.locked > 10,
        "should lock many nodes, got {}",
        summary.locked
    );
    let row = |label: &str| {
        summary
            .rows
            .iter()
            .find(|r| r.label == label)
            .unwrap_or_else(|| panic!("missing summary row {label}: {:?}", summary.rows))
    };
    // rake hits aggregate targets closely at reached situations
    for (label, target) in [("flop fold vs bet", 65.0), ("turn fold vs bet", 60.0)] {
        let r = row(label);
        assert!(
            (r.achieved - target).abs() < 8.0,
            "{label}: target {target} achieved {}",
            r.achieved
        );
    }
    let cb = row("turn bet (initiative)");
    assert!(
        (cb.achieved - 60.0).abs() < 10.0,
        "turn barrel: target 60 achieved {}",
        cb.achieved
    );

    // the manually locked node kept its label (point read > profile)
    assert!(
        s.list_locks().iter().any(|l| l.contains("my read")),
        "manual lock should survive: {:?}",
        s.list_locks()
    );

    // spot-check a live node: IP facing the flop 50% bet folds ~65%
    let f = agg_freq(&s, &[PathStep::Action { index: 1 }], "fold");
    assert!(
        (f - 0.65).abs() < 0.08,
        "IP facing flop bet should fold ~65%, got {f}"
    );

    // hero's max-exploit EV vs the honest-folding villain must beat
    // equilibrium — the whole point of modeling the player
    let br0_after = s.traverse_br(0, 0, &w_ip, Dealt::default());
    let ev_after: f64 = w_oop
        .iter()
        .zip(&br0_after)
        .map(|(&w, &v)| w as f64 * v as f64)
        .sum();
    assert!(
        ev_after > base_ev + 0.1,
        "exploit EV should grow vs a 65% folder: {base_ev:.3} -> {ev_after:.3}"
    );

    // idempotent re-apply: same lock count, no compounding
    let again = s.lock_profile(1, &stats(), Some(1)).unwrap();
    assert_eq!(summary.locked, again.locked);
    for (a, b) in summary.rows.iter().zip(again.rows.iter()) {
        assert!(
            (a.achieved - b.achieved).abs() < 0.5,
            "re-apply drifted: {} {} -> {}",
            a.label,
            a.achieved,
            b.achieved
        );
    }

    // clear removes profile locks but not the manual one
    let cleared = s.clear_profile_locks();
    assert_eq!(cleared, again.locked);
    assert_eq!(s.list_locks().len(), 1, "manual lock remains");
}

// ---- usual bet size, and leading apart from stabbing ----------------------

/// A flop with a real choice of sizes: bets of 33% and 75% of the pot or
/// all-in (four times the pot), raises of 60% or all-in.
fn menu_spot() -> Spot {
    // later streets also let OOP lead into the player who bet the last one
    let later = || StreetSizing {
        donk: parse_sizes("75").unwrap(),
        ..sizing("75", "")
    };
    let s = |_p: usize| [sizing("33,75,a", "60,a"), later(), later()];
    Spot::new(SpotConfig {
        board: "Qs7h2d".to_string(),
        range_oop: "AA,KK,QQ,99,77,55,AQs,KQs,QJs,T9s,87s,AQo,KQo,A5s".to_string(),
        range_ip: "AA,KK,QQ,JJ,TT,88,66,AKs,AQs,KQs,JTs,98s,76s,AKo,AJo".to_string(),
        tree: TreeConfig {
            starting_pot: 10.0,
            effective_stack: 40.0,
            oop: s(0),
            ip: s(1),
            ..Default::default()
        },
    })
    .unwrap()
}

fn menu_solver() -> Solver {
    let mut solver = Solver::new(Arc::new(menu_spot()));
    for _ in 0..80 {
        solver.iterate();
    }
    solver
}

/// Reach-weighted share of each action at a node, by its label.
fn shares(s: &Solver, path: &[PathStep]) -> Vec<(String, f64)> {
    let view = s.node_view(path).unwrap();
    let p = view.player.expect("action node") as usize;
    let mut out: Vec<(String, f64)> = view
        .actions
        .iter()
        .map(|a| (a.label.clone(), 0.0))
        .collect();
    let mut den = 0f64;
    for h in &view.players[p].hands {
        den += h.reach as f64;
        for (a, f) in h.strategy.as_ref().unwrap().iter().enumerate() {
            out[a].1 += h.reach as f64 * *f as f64;
        }
    }
    for o in &mut out {
        o.1 /= den.max(1e-12);
    }
    out
}

fn share_of(shares: &[(String, f64)], what: &str) -> f64 {
    shares
        .iter()
        .filter(|(l, _)| l.contains(what))
        .map(|x| x.1)
        .sum()
}

const CHECK: PathStep = PathStep::Action { index: 0 };

#[test]
fn a_usual_bet_size_takes_the_nearest_size_on_the_menu() {
    let mut s = menu_solver();
    let mut maniac = stats();
    maniac.cbet = [80.0, 60.0, 40.0];
    maniac.raise_bet = 20.0;
    maniac.fold_to_bet = [20.0, 20.0, 20.0];

    // 75% of the pot is on the menu: every bet goes there, none all-in
    maniac.bet_pct = Some(75.0);
    s.lock_profile(1, &maniac, Some(1)).unwrap();
    let bets = shares(&s, &[CHECK]);
    assert!(
        (share_of(&bets, "(75%)") - 0.80).abs() < 0.03,
        "c-bet 80% at the 75% size: {bets:?}"
    );
    assert!(
        share_of(&bets, "(33%)") < 1e-6 && share_of(&bets, "All-in") < 1e-6,
        "{bets:?}"
    );
    // facing OOP's 75% bet the raises are 60% of the pot or all-in (130%)
    let raises = shares(&s, &[PathStep::Action { index: 2 }]);
    assert!(
        (share_of(&raises, "Raise") - 0.20).abs() < 0.03 && share_of(&raises, "All-in") < 1e-6,
        "raise 20% at the 60% size: {raises:?}"
    );

    // a pot-sized habit: still the 75% bet (all-in is four pots away), but
    // the raise nearest to a pot is now the all-in
    maniac.bet_pct = Some(100.0);
    s.lock_profile(1, &maniac, Some(1)).unwrap();
    let bets = shares(&s, &[CHECK]);
    assert!((share_of(&bets, "(75%)") - 0.80).abs() < 0.03, "{bets:?}");
    let raises = shares(&s, &[PathStep::Action { index: 2 }]);
    assert!(
        (share_of(&raises, "All-in") - 0.20).abs() < 0.03 && share_of(&raises, "Raise") < 1e-6,
        "{raises:?}"
    );

    // small and huge habits reach the ends of the menu
    maniac.bet_pct = Some(20.0);
    s.lock_profile(1, &maniac, Some(1)).unwrap();
    assert!((share_of(&shares(&s, &[CHECK]), "(33%)") - 0.80).abs() < 0.03);
    maniac.bet_pct = Some(500.0);
    s.lock_profile(1, &maniac, Some(1)).unwrap();
    assert!((share_of(&shares(&s, &[CHECK]), "All-in") - 0.80).abs() < 0.03);

    // halfway between two sizes goes to the smaller one
    maniac.bet_pct = Some(54.0);
    s.lock_profile(1, &maniac, Some(1)).unwrap();
    assert!((share_of(&shares(&s, &[CHECK]), "(33%)") - 0.80).abs() < 0.03);
}

#[test]
fn a_bigger_bet_folds_more_hands() {
    let mut s = menu_solver();
    let mut p = stats();
    p.fold_to_bet = [45.0, 45.0, 45.0];
    p.raise_bet = 11.0;
    // IP facing OOP's bet of 33%, of 75% and all-in (four pots)
    let folds = |s: &Solver| {
        [1, 2, 3].map(|i| share_of(&shares(s, &[PathStep::Action { index: i }]), "Fold"))
    };
    let close = |got: [f64; 3], want: [f64; 3]| {
        let far = got.iter().zip(want).any(|(g, w)| (g - w).abs() > 0.02);
        assert!(!far, "folds {got:?}, not {want:?}");
    };
    let rows = s.lock_profile(1, &p, Some(1)).unwrap().rows;
    // 45% to a bet of 40%: as a bluff of the size risks, an all-in like one
    // half as big
    close(folds(&s), [0.403, 0.605, 0.803]);
    // a fifth of the hands that stay raise, whatever the size
    let small = shares(&s, &[PathStep::Action { index: 1 }]);
    let raised = 1.0 - share_of(&small, "Fold") - share_of(&small, "Call");
    assert!((raised - 0.2 * 0.597).abs() < 0.02, "{small:?}");
    // the summary asks for what the sizes met here ask for, and gets it
    let row = rows.iter().find(|r| r.label == "flop fold vs bet").unwrap();
    assert!((row.achieved - row.target).abs() < 2.0, "{row:?}");
    // a raise of its own bet, of about a pot and all-in: far fewer folds
    for (raise, want) in [(2, 0.356), (3, 0.453)] {
        let path = [0, 1, raise].map(|index| PathStep::Action { index });
        let fold = share_of(&shares(&s, &path), "Fold");
        assert!((fold - want).abs() < 0.02, "raise {raise}: folds {fold}");
    }

    // a player who minds the size more, one who does not mind it at all
    p.fold_to_pot = Some(70.0);
    s.lock_profile(1, &p, Some(1)).unwrap();
    close(folds(&s), [0.384, 0.667, 0.890]);
    p.fold_to_pot = Some(45.0);
    let rows = s.lock_profile(1, &p, Some(1)).unwrap().rows;
    for f in folds(&s) {
        assert!((f - 0.45).abs() < 0.02, "the same to every size: {f}");
    }
    let row = rows.iter().find(|r| r.label == "flop fold vs bet").unwrap();
    assert!((row.target - 45.0).abs() < 1e-3, "{row:?}");

    // never and always stay never and always
    p.fold_to_pot = None;
    p.fold_to_bet = [0.0, 100.0, 45.0];
    s.lock_profile(1, &p, Some(1)).unwrap();
    assert!(folds(&s).iter().all(|&f| f < 1e-6), "{:?}", folds(&s));
}

/// What a model did to a solve is part of the solve. One from before the folds
/// followed the size of a bet opens with the folds it was solved against. They
/// move when the model is put on again.
#[test]
fn a_saved_solve_keeps_the_model_it_was_made_with() {
    let mut river = menu_spot().config;
    river.board = "Qs7h2d4c8s".into();
    for sizes in [&mut river.tree.oop, &mut river.tree.ip] {
        sizes[2] = sizes[0].clone();
    }
    let mut s = Solver::new(Arc::new(Spot::new(river).unwrap()));
    for _ in 0..100 {
        s.iterate();
    }
    let mut p = stats();
    p.fold_to_bet = [45.0; 3];
    // one number for every size, as every model had it until then
    p.fold_to_pot = Some(45.0);
    s.lock_profile(1, &p, Some(1)).unwrap();
    let path = std::env::temp_dir().join("gto_test_model_in_a_save.gto");
    let path = path.to_str().unwrap().to_string();
    s.save(&path).unwrap();
    let mut loaded = Solver::load(&path).unwrap();
    std::fs::remove_file(&path).ok();
    for _ in 0..20 {
        loaded.iterate();
    }
    assert!(s.locks.len() > 3);
    assert_eq!(loaded.locks, s.locks, "opened and solved on");
    assert_eq!(loaded.lock_labels, s.lock_labels);

    let folds = |s: &Solver| {
        let fold = |index| share_of(&shares(s, &[PathStep::Action { index }]), "Fold");
        (fold(1), fold(3)) // a third of the pot, all-in
    };
    let (small, big) = folds(&loaded);
    assert!((small - big).abs() < 0.02, "{small} and {big}");
    // the model as its file has it: without the field that came later
    p.fold_to_pot = None;
    loaded.lock_profile(1, &p, Some(1)).unwrap();
    let (small, big) = folds(&loaded);
    assert!(small < 0.38 && big > 0.7, "{small} and {big}");
}

#[test]
fn a_usual_bet_size_bets_the_hands_the_solve_bets_at_any_size() {
    let mut s = menu_solver();
    // how much the solve bets each hand after a check, all sizes together
    let solved: Vec<f32> = s.node_view(&[CHECK]).unwrap().players[1]
        .hands
        .iter()
        .map(|h| h.strategy.as_ref().unwrap()[1..].iter().sum())
        .collect();
    let mut p = stats();
    p.cbet = [50.0, 50.0, 50.0];
    p.bet_pct = Some(400.0); // all-in, a size the solve hardly uses here
    s.lock_profile(1, &p, Some(1)).unwrap();
    let view = s.node_view(&[CHECK]).unwrap();
    let jam: Vec<f32> = view.players[1]
        .hands
        .iter()
        .map(|h| *h.strategy.as_ref().unwrap().last().unwrap())
        .collect();
    // order kept: a hand the solve bets more never jams less
    let mut pairs: Vec<(f32, f32)> = solved.iter().copied().zip(jam.iter().copied()).collect();
    pairs.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    for w in pairs.windows(2) {
        assert!(
            w[1].1 >= w[0].1 - 1e-4,
            "bets more in the solve ({} vs {}) but jams less ({} vs {})",
            w[1].0,
            w[0].0,
            w[1].1,
            w[0].1
        );
    }
}

#[test]
fn old_profiles_keep_the_smallest_or_largest_size() {
    let mut s = menu_solver();
    let mut p = stats(); // bet_size "min", no usual bet
    s.lock_profile(1, &p, Some(1)).unwrap();
    let small = shares(&s, &[CHECK]);
    assert!(
        share_of(&small, "(75%)") < 1e-6 && share_of(&small, "All-in") < 1e-6,
        "{small:?}"
    );
    assert!(share_of(&small, "(33%)") > 0.5, "{small:?}");
    p.bet_size = "max".into();
    s.lock_profile(1, &p, Some(1)).unwrap();
    let big = shares(&s, &[CHECK]);
    assert!(
        share_of(&big, "(33%)") < 1e-6 && share_of(&big, "(75%)") < 1e-6,
        "{big:?}"
    );
    assert!(share_of(&big, "All-in") > 0.5, "{big:?}");
}

#[test]
fn leading_into_the_raiser_and_stabbing_have_their_own_rates() {
    let turn = PathStep::Card { card: "3c".into() };
    let bet = |s: &Solver, path: &[PathStep]| 1.0 - share_of(&shares(s, path), "Check");

    // OOP is the player; IP raised last before the flop
    let mut s = menu_solver();
    let mut p = stats();
    p.donk = 99.0; // must not be read once lead and stab are set
    p.lead = Some(5.0);
    p.stab = Some(60.0);
    let summary = s.lock_profile(0, &p, Some(1)).unwrap();
    // the flop: betting into the raiser is a lead
    assert!(
        (bet(&s, &[]) - 0.05).abs() < 0.03,
        "flop lead {}",
        bet(&s, &[])
    );
    // the raiser checked the flop back: the turn bet is a stab
    let probe = [CHECK, CHECK, turn.clone()];
    assert!(
        (bet(&s, &probe) - 0.60).abs() < 0.08,
        "turn stab {}",
        bet(&s, &probe)
    );
    // the raiser bet the flop and was called: the turn bet is a lead again
    let called = [
        CHECK,
        PathStep::Action { index: 1 },
        PathStep::Action { index: 1 },
        turn.clone(),
    ];
    assert!(
        (bet(&s, &called) - 0.05).abs() < 0.04,
        "turn lead {}",
        bet(&s, &called)
    );
    let row = |label: &str| {
        summary
            .rows
            .iter()
            .find(|r| r.label == label)
            .unwrap_or_else(|| panic!("missing row {label}: {:?}", summary.rows))
    };
    assert_eq!(row("lead (into the raiser)").target, 5.0);
    assert_eq!(row("stab (after a check)").target, 60.0);
    assert!(
        s.list_locks().iter().any(|l| l.contains("flop lead 5%"))
            && s.list_locks().iter().any(|l| l.contains("turn stab 60%")),
        "{:?}",
        s.list_locks()
    );

    // (a new profile first clears the last one, so one solve serves them all)
    // IP is the player and OOP raised last: betting after his check is a stab
    s.lock_profile(1, &p, Some(0)).unwrap();
    assert!(
        (bet(&s, &[CHECK]) - 0.60).abs() < 0.05,
        "stab {}",
        bet(&s, &[CHECK])
    );

    // nobody raised before the flop: no one to lead into, so a stab
    s.lock_profile(0, &p, None).unwrap();
    assert!(
        (bet(&s, &[]) - 0.60).abs() < 0.05,
        "limped pot {}",
        bet(&s, &[])
    );

    // an old profile has one number for both
    let mut old = stats();
    old.donk = 30.0;
    let summary = s.lock_profile(0, &old, Some(1)).unwrap();
    assert!((bet(&s, &[]) - 0.30).abs() < 0.04);
    assert!((bet(&s, &probe) - 0.30).abs() < 0.08);
    assert!(summary.rows.iter().filter(|r| r.target == 30.0).count() >= 2);
}

#[test]
fn new_fields_are_optional_in_saved_profiles_and_checked() {
    // a profile saved before the new boxes existed
    let old: PostflopStats = serde_json::from_str(
        r#"{"cbet":[65,55,45],"fold_to_bet":[45,48,52],"raise_bet":9,"donk":8,"bet_size":"max"}"#,
    )
    .unwrap();
    assert!(old.lead.is_none() && old.stab.is_none() && old.bet_pct.is_none());
    assert!(old.fold_to_pot.is_none());
    let text = serde_json::to_string(&old).unwrap();
    for field in ["lead", "stab", "bet_pct", "fold_to_pot"] {
        assert!(!text.contains(field), "{text}");
    }
    let new: PostflopStats = serde_json::from_str(
        r#"{"cbet":[65,55,45],"fold_to_bet":[45,48,52],"raise_bet":9,"donk":8,"lead":4,"stab":40,"bet_pct":75}"#,
    )
    .unwrap();
    assert_eq!(
        (new.lead, new.stab, new.bet_pct),
        (Some(4.0), Some(40.0), Some(75.0))
    );

    let mut s = menu_solver();
    let locks = s.list_locks();
    for bad in [
        PostflopStats {
            bet_pct: Some(-1.0),
            ..stats()
        },
        PostflopStats {
            bet_pct: Some(f32::NAN),
            ..stats()
        },
        PostflopStats {
            lead: Some(101.0),
            ..stats()
        },
        PostflopStats {
            stab: Some(-5.0),
            ..stats()
        },
        PostflopStats {
            fold_to_pot: Some(120.0),
            ..stats()
        },
    ] {
        assert!(s.lock_profile(1, &bad, Some(1)).is_err());
    }
    assert_eq!(locks, s.list_locks(), "a refused profile changes nothing");
}

#[test]
fn built_in_types_bet_a_real_size_and_lead_less_than_they_stab() {
    for name in ["Whale", "Nit", "Calling station", "LAG", "Maniac", "TAG"] {
        let p = solver::preflop::archetype_postflop(name);
        p.validate().unwrap();
        let (lead, stab) = (p.lead.unwrap(), p.stab.unwrap());
        assert!(lead < stab, "{name}: lead {lead} stab {stab}");
        assert!(
            p.bet_pct.is_some_and(|b| (25.0..=100.0).contains(&b)),
            "{name}"
        );
    }
}

#[test]
fn tight_profile_still_locks_deep_river_lines_on_rainbow_flop() {
    // Rainbow flop (Qs7h2d): no suit isomorphism, so turn * river card weight
    // is 1 / (45 * 44) = 1 / 1980. Baking orbit/divisor into `reach` before
    // the `eps = root_mass * 1e-6` skip caused deep river lines after a 2%
    // flop raise and tight calls to drop below `eps` and remain unlocked.
    let s = || [sizing("50", "50"), sizing("50", ""), sizing("50", "")];
    let spot = Spot::new(SpotConfig {
        board: "Qs7h2d".to_string(),
        range_oop: "AA,KK,QQ,99,77,AQs,KQs,T9s,87s,A5s".to_string(),
        range_ip: "AA,KK,QQ,99,77,AQs,KQs,T9s,87s,A5s".to_string(),
        tree: TreeConfig {
            starting_pot: 10.0,
            effective_stack: 300.0,
            max_raises: 2,
            oop: s(),
            ip: s(),
            ..Default::default()
        },
    })
    .unwrap();
    let mut solver = Solver::new(Arc::new(spot));
    for _ in 0..15 {
        solver.iterate();
    }
    let tight = PostflopStats {
        contextual_betting: None,
        cbet: [50.0, 50.0, 50.0],
        fold_to_bet: [75.0, 75.0, 75.0],
        fold_to_pot: None,
        raise_bet: 2.0,
        donk: 10.0,
        bet_size: "min".into(),
        lead: None,
        stab: None,
        bet_pct: None,
    };
    solver.lock_profile(0, &tight, Some(1)).unwrap();

    let push_kind = |path: &mut Vec<PathStep>, kind: &str| {
        let view = solver.node_view(path).unwrap();
        let idx = view
            .actions
            .iter()
            .position(|a| a.kind == kind)
            .unwrap_or_else(|| panic!("no {kind:?} action at {path:?}: {:?}", view.actions));
        path.push(PathStep::Action { index: idx });
    };

    let mut path = Vec::new();
    // Flop: OOP check -> IP bet -> OOP raise (2%) -> IP 3-bet -> OOP call (25%)
    push_kind(&mut path, "check");
    push_kind(&mut path, "bet");
    push_kind(&mut path, "raise");
    push_kind(&mut path, "raise");
    push_kind(&mut path, "call");
    // Turn 3c: OOP check -> IP bet -> OOP call (25%)
    path.push(PathStep::Card { card: "3c".into() });
    push_kind(&mut path, "check");
    push_kind(&mut path, "bet");
    push_kind(&mut path, "call");
    // River 4c: OOP check -> IP bet -> OOP faces river bet
    path.push(PathStep::Card { card: "4c".into() });
    push_kind(&mut path, "check");
    push_kind(&mut path, "bet");

    let view = solver.node_view(&path).unwrap();
    assert_eq!(view.player, Some(0), "OOP should act at the river node");
    assert!(
        view.locked,
        "deep river node must be locked despite 1/(45*44) runout weight"
    );
}
