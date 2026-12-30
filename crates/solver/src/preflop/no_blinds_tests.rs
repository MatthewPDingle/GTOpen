//! Nobody posts a blind, everyone antes. The first seat opens the betting and
//! may check, before the flop and after it, and the button is last.

use std::sync::{Arc, OnceLock};

use super::{equity::EquityTable, *};

fn table() -> Arc<EquityTable> {
    static T: OnceLock<Arc<EquityTable>> = OnceLock::new();
    T.get_or_init(|| Arc::new(EquityTable::build(200))).clone()
}

/// As the page builds it: no limps, because there is nothing to call.
fn four() -> PreflopConfig {
    serde_json::from_value(serde_json::json!({
        "positions": ["UTG", "HJ", "CO", "BTN"], "posts": [0.0, 0.0, 0.0, 0.0], "stack": 30.0,
        "ante": 1.0, "limp": false, "open_raises": [3.0], "raise_mults": [3.0],
        "max_raises": 2, "add_allin": false, "allin_threshold": 1.0, "realization": "static"
    }))
    .unwrap()
}

fn step(s: &PreflopSolver, node: usize, kind: &str) -> usize {
    let at = s.nodes[node].actions.iter().position(|a| a.kind == kind);
    s.child(
        node,
        at.unwrap_or_else(|| panic!("no {kind} at node {node}")),
    )
}

#[test]
fn everyone_can_check_to_the_flop() {
    let c = four();
    assert_eq!(c.preflop_order(), [0, 1, 2, 3]);
    assert_eq!(c.postflop_order(), [0, 1, 2, 3]);
    assert_eq!(c.unraised_winner(), None);
    let s = PreflopSolver::new(c.clone(), table()).unwrap();
    assert_eq!(estimate_tree(&c).unwrap().nodes as usize, s.nodes.len());
    let mut node = 0;
    for seat in 0..4 {
        let nd = &s.nodes[node];
        assert_eq!((nd.actor, nd.pot), (seat, 4.0));
        let menu: Vec<_> = nd.actions.iter().map(|a| a.label.as_str()).collect();
        assert_eq!(menu, ["Check", "Raise 3"], "checking is free: no fold");
        node = step(&s, node, "check");
    }
    let flop = &s.nodes[node];
    assert!(flop.actions.is_empty(), "the betting is over");
    assert_eq!((flop.pot, &flop.invested), (4.0, &vec![1.0; 4]));
}

#[test]
fn a_raise_gives_those_who_checked_another_turn() {
    let s = PreflopSolver::new(four(), table()).unwrap();
    let raised = step(&s, step(&s, 0, "check"), "raise");
    let back = step(&s, step(&s, raised, "fold"), "fold");
    let nd = &s.nodes[back];
    assert_eq!(nd.actor, 0);
    let menu: Vec<_> = nd.actions.iter().map(|a| a.label.as_str()).collect();
    assert_eq!(menu, ["Fold", "Call 3", "3-bet 9"]);
    // four antes, the raise and the call
    let flop = &s.nodes[step(&s, back, "call")];
    assert_eq!(
        (flop.pot, &flop.invested),
        (10.0, &vec![4.0, 4.0, 1.0, 1.0])
    );
}
