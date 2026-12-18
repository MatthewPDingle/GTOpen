//! throwaway: WHY for every pair of actions at a few decisions
use solver::{query::PathStep, Solver};
use std::time::Instant;

#[test]
#[ignore]
fn dump() {
    let save = std::env::var("WHY_SAVE").unwrap();
    let mut s = Solver::load(&save).unwrap();
    s.ensure_symmetric();
    let paths: Vec<(String, Vec<PathStep>)> = serde_json::from_str::<
        Vec<(String, Vec<serde_json::Value>)>,
    >(&std::env::var("WHY_PATHS").unwrap())
    .unwrap()
    .into_iter()
    .map(|(n, p)| {
        (
            n,
            p.into_iter()
                .map(|v| match v.as_u64() {
                    Some(i) => PathStep::Action { index: i as usize },
                    None => PathStep::Card {
                        card: v.as_str().unwrap().into(),
                    },
                })
                .collect(),
        )
    })
    .collect();
    let mut out = serde_json::Map::new();
    for (name, path) in paths {
        let name = name.as_str();
        let view = s.node_view(&path).unwrap();
        let p = view.player.unwrap() as usize;
        let na = view.actions.len();
        let ex = s.exploit_view(&path, p).unwrap();
        let board: Vec<u8> = solver::cards::parse_cards(&view.board.join("")).unwrap();
        let grp = |pl: usize| -> Vec<u16> {
            s.spot.hands[pl]
                .iter()
                .map(|h| {
                    let (m, d) = solver::report::classify(&board, h.c1, h.c2);
                    solver::reasons::story_group(m, d)
                })
                .collect()
        };
        let groups = grp(1 - p);
        let own = grp(p);
        let mut pairs = Vec::new();
        for base in 0..na {
            for target in base + 1..na {
                let t = Instant::now();
                let plan = match s.reasons_plan(&path, Some(base), Some(target)) {
                    Ok(p) => p,
                    Err(e) => {
                        eprintln!("{name} {base}->{target}: {e}");
                        continue;
                    }
                };
                let mut acc = s.reasons_acc(&plan, &groups).unwrap();
                s.reasons_step(&plan, 0..plan.len(), &groups, &mut acc);
                let v = s.reasons_finish(&plan, &acc);
                eprintln!(
                    "{name} {} over {}: {:.1}s shares {:.3} {:.3} solved {} {}",
                    view.actions[target].label,
                    view.actions[base].label,
                    t.elapsed().as_secs_f64(),
                    v.target_share,
                    v.base_share,
                    v.target_solved,
                    v.base_solved
                );
                pairs.push(serde_json::to_value(&v).unwrap());
            }
        }
        let hands: Vec<_> = view.players[p]
            .hands
            .iter()
            .zip(&ex.hands)
            .zip(&own)
            .map(|((h, e), g)| {
                serde_json::json!({"combo": h.combo, "reach": h.reach, "strategy": h.strategy, "evs": e.evs, "group": g})
            })
            .collect();
        out.insert(
            name.to_string(),
            serde_json::json!({"player": p, "board": view.board, "pot": view.pot,
                "actions": view.actions, "hands": hands, "pairs": pairs, "story": solver::reasons::STORY}),
        );
    }
    std::fs::write(
        std::env::var("WHY_OUT").unwrap(),
        serde_json::to_string(&out).unwrap(),
    )
    .unwrap();
}
