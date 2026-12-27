//! The report sweep (solver::report) must reproduce node_view's numbers:
//! at the root exactly (same reach × valid weighting), and at a pooled turn
//! node the per-card node_views combined with the same weights.

use std::sync::Arc;

use solver::{
    query::{NodeView, PathStep},
    tree::{parse_sizes, StreetSizing, TreeConfig},
    Solver, Spot, SpotConfig,
};

fn sizing(bet: &str, raise: &str) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    }
}

fn solved() -> Solver {
    let config = SpotConfig {
        board: "Th9h2c".to_string(),
        range_oop: "QQ,JJ,TT,99,AhKh,AsKs,87s,A5s,K9s".to_string(),
        range_ip: "AA,KK,AQs,JTs,T9s,66,Q8s".to_string(),
        tree: TreeConfig {
            starting_pot: 60.0,
            effective_stack: 200.0,
            oop: [sizing("50", "60"), sizing("50", ""), sizing("50", "")],
            ip: [sizing("50", "60"), sizing("50", ""), sizing("50", "")],
            ..Default::default()
        },
    };
    let mut s = Solver::new(Arc::new(Spot::new(config).unwrap()));
    for _ in 0..120 {
        s.iterate();
    }
    s.ensure_symmetric();
    s
}

/// (ev, eq, freqs) of a node_view for player p, pair-mass weighted.
fn view_stats(v: &NodeView, p: usize) -> (f64, f64, Vec<f64>, f64) {
    let (mut wev, mut weq, mut w, mut weqw) = (0f64, 0f64, 0f64, 0f64);
    let na = v.actions.len();
    let mut fs = vec![0f64; na];
    for h in &v.players[p].hands {
        let Some(ev) = h.ev else { continue };
        let wt = h.reach as f64 * h.valid as f64;
        if wt <= 0.0 {
            continue;
        }
        w += wt;
        wev += wt * ev as f64;
        if let Some(eq) = h.eq {
            weq += wt * eq as f64;
            weqw += wt;
        }
        if let Some(st) = &h.strategy {
            for a in 0..na {
                fs[a] += wt * st[a] as f64;
            }
        }
    }
    (
        wev / w,
        weq / weqw.max(1e-12),
        fs.iter().map(|f| f / w).collect(),
        w,
    )
}

#[test]
fn root_matches_node_view() {
    let s = solved();
    let lines = s.report_lines();
    let root = lines.get("").expect("root recorded");
    assert_eq!(root.kind, "action");
    let v = s.node_view(&[]).unwrap();
    let actor = v.player.unwrap() as usize;
    for p in 0..2 {
        let (ev, eq, freqs, _) = view_stats(&v, p);
        let ps = &root.players[p];
        assert!(
            (ps.ev as f64 - ev).abs() < 2e-3,
            "p{p} ev {} vs {ev}",
            ps.ev
        );
        assert!(
            (ps.eq.unwrap() as f64 - eq).abs() < 2e-3,
            "p{p} eq {:?} vs {eq}",
            ps.eq
        );
        if p == actor {
            for a in 0..freqs.len() {
                assert!((root.freqs[a] as f64 - freqs[a]).abs() < 2e-3, "freq {a}");
            }
            // category shares partition the actor's range mass
            let cats = ps.cats.as_ref().expect("root is a full node");
            let made_w: f32 = cats.made.iter().map(|c| c.w).sum();
            assert!(
                (made_w - ps.w).abs() < 1e-2 * ps.w.max(1.0),
                "{made_w} vs {}",
                ps.w
            );
        }
    }
    // pot-share convention survives the sweep
    let pot = root.pot;
    let sum = root.players[0].ev as f64 + root.players[1].ev as f64;
    assert!(
        (sum - pot).abs() < 0.05,
        "EV_OOP + EV_IP = {sum}, pot {pot}"
    );
}

#[test]
fn pooled_turn_matches_per_card_views() {
    let s = solved();
    let lines = s.report_lines();
    let root = lines.get("").unwrap();
    let ci = root
        .kinds
        .iter()
        .position(|k| k == "check")
        .expect("root has a check");
    let k1 = format!("a{ci}");
    let ip = lines.get(&k1).unwrap();
    let cj = ip
        .kinds
        .iter()
        .position(|k| k == "check")
        .expect("IP has a check");
    let k2 = format!("{k1},a{cj}");
    assert_eq!(
        lines.get(&k2).unwrap().kind,
        "chance",
        "check-check ends the flop"
    );
    let k3 = format!("{k2},c");
    let turn = lines.get(&k3).expect("first turn decision recorded");
    assert_eq!(turn.kind, "action");
    let actor = turn.actor.unwrap() as usize;

    // pool the per-card node_views with the same weights
    let chance = s
        .node_view(&[
            PathStep::Action { index: ci },
            PathStep::Action { index: cj },
        ])
        .unwrap();
    let cards = chance.available_cards.unwrap();
    let mut wev = [0f64; 2];
    let mut weq = [0f64; 2];
    let mut w = [0f64; 2];
    let mut fs = vec![0f64; turn.freqs.len()];
    // the same pooling again, per kind of turn card
    let flop = solver::cards::parse_cards("Th9h2c").unwrap();
    let nk = solver::report::TURN_KINDS.len();
    let mut kind_w = vec![[0f64; 2]; nk];
    let mut kind_wev = vec![[0f64; 2]; nk];
    let mut kind_fs = vec![vec![0f64; turn.freqs.len()]; nk];
    let mut kind_cards = vec![0u32; nk];
    for c in &cards {
        let v = s
            .node_view(&[
                PathStep::Action { index: ci },
                PathStep::Action { index: cj },
                PathStep::Card { card: c.clone() },
            ])
            .unwrap();
        let is = solver::report::turn_kinds(&flop, solver::cards::card_from_str(c).unwrap());
        assert!(is.iter().any(|&on| on), "{c} is some kind of turn card");
        for (k, _) in is.iter().enumerate().filter(|(_, on)| **on) {
            kind_cards[k] += 1;
        }
        for p in 0..2 {
            let (ev, eq, freqs, wt) = view_stats(&v, p);
            wev[p] += wt * ev;
            weq[p] += wt * eq;
            w[p] += wt;
            if p == actor {
                for a in 0..fs.len() {
                    fs[a] += wt * freqs[a];
                }
            }
            for (k, _) in is.iter().enumerate().filter(|(_, on)| **on) {
                kind_w[k][p] += wt;
                kind_wev[k][p] += wt * ev;
                if p == actor {
                    for a in 0..fs.len() {
                        kind_fs[k][a] += wt * freqs[a];
                    }
                }
            }
        }
    }
    // the turn-card split holds each kind's own pooled numbers
    assert_eq!(
        turn.turns.len(),
        nk,
        "a flop's first turn decision is split"
    );
    for (k, name) in solver::report::TURN_KINDS.iter().enumerate() {
        let t = &turn.turns[k];
        assert_eq!(t.cards, kind_cards[k], "{name}: cards");
        if kind_cards[k] == 0 {
            continue;
        }
        for p in 0..2 {
            let ev = kind_wev[k][p] / kind_w[k][p];
            assert!(
                (t.ev[p] as f64 - ev).abs() < 3e-3,
                "{name} p{p} ev {} vs {ev}",
                t.ev[p]
            );
            assert!(
                (t.w[p] as f64 - kind_w[k][p]).abs() < 1e-3 * kind_w[k][p].max(1.0),
                "{name} p{p} weight"
            );
        }
        for a in 0..fs.len() {
            let f = kind_fs[k][a] / kind_w[k][actor];
            assert!(
                (t.freqs[a] as f64 - f).abs() < 3e-3,
                "{name} freq {a}: {} vs {f}",
                t.freqs[a]
            );
        }
    }
    // an overcard to T-9-2 exists, and the flop's own decisions are not split
    let over = solver::report::TURN_KINDS
        .iter()
        .position(|k| *k == "over")
        .unwrap();
    assert!(turn.turns[over].cards > 0);
    assert!(root.turns.is_empty());
    for p in 0..2 {
        let ev = wev[p] / w[p];
        let eq = weq[p] / w[p];
        let ps = &turn.players[p];
        assert!(
            (ps.ev as f64 - ev).abs() < 3e-3,
            "p{p} pooled ev {} vs {ev}",
            ps.ev
        );
        assert!(
            (ps.eq.unwrap() as f64 - eq).abs() < 3e-3,
            "p{p} pooled eq {:?} vs {eq}",
            ps.eq
        );
    }
    for a in 0..fs.len() {
        let f = fs[a] / w[actor];
        assert!(
            (turn.freqs[a] as f64 - f).abs() < 3e-3,
            "pooled freq {a}: {} vs {f}",
            turn.freqs[a]
        );
    }
    // river lines are capped at the first response; deeper river shapes are absent
    let river_lines: Vec<(&String, &solver::report::LineSummary)> = lines
        .iter()
        .filter(|(k, _)| k.matches('c').count() == 2)
        .collect();
    assert!(!river_lines.is_empty(), "river nodes recorded");
    let mut saw_response = false;
    for (k, v) in &river_lines {
        assert_eq!(v.street, 2, "key {k} should be on the river");
        let (_, tail) = k.rsplit_once('c').unwrap();
        let river_actions = tail.split(',').filter(|s| s.starts_with('a')).count();
        assert!(
            river_actions <= 1,
            "river line {k} exceeded first-response cap ({river_actions} river actions)"
        );
        if river_actions == 1 {
            saw_response = true;
        }
    }
    assert!(
        saw_response,
        "first-response river nodes should be recorded"
    );
}
