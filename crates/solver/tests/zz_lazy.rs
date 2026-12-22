//! scratch: rounds and visits to target, plain against lazy
use solver::{
    idle::{Idle, Rule},
    tree::*,
    Solver, Spot, SpotConfig, Storage,
};
use std::sync::{atomic::Ordering, Arc};

fn config(board: &str, menu: &str, stack: f64) -> SpotConfig {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../bench_spot.json");
    let mut cfg: SpotConfig =
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    cfg.board = board.into();
    if let Ok(r) = std::env::var("OOP") {
        cfg.range_oop = r;
    }
    if let Ok(r) = std::env::var("IP") {
        cfg.range_ip = r;
    }
    let street = |text: &str| {
        let (bet, raise) = text.split_once('/').unwrap();
        StreetSizing {
            bet: parse_sizes(bet).unwrap(),
            raise: parse_sizes(raise).unwrap(),
            donk: vec![],
        }
    };
    let streets: Vec<StreetSizing> = menu.split('|').map(street).collect();
    let streets: [StreetSizing; 3] = streets.try_into().unwrap();
    cfg.tree.effective_stack = stack;
    cfg.tree.max_raises = 3;
    cfg.tree.allin_threshold = 0.67;
    cfg.tree.oop = streets.clone();
    cfg.tree.ip = streets;
    cfg
}

#[test]
#[ignore]
fn lazy() {
    let env = |k: &str, d: &str| std::env::var(k).unwrap_or(d.into());
    let targets: Vec<f64> = env("TARGETS", "1,0.5,0.3,0.1")
        .split(',')
        .map(|x| x.parse().unwrap())
        .collect();
    // "every:share:from:batch"
    let ways: Vec<String> = env("WAYS", "1:0:100000:1")
        .split(' ')
        .map(String::from)
        .collect();
    let max: u32 = env("MAX", "600").parse().unwrap();
    for board in env("BOARDS", "Ks7h2d5c").split(',') {
        for menu in env("MENUS", "33 75 125/60|33 75 125/60|33 75 125/60").split(';') {
            let spot = Arc::new(
                Spot::new(config(board, menu, env("STACK", "600").parse().unwrap())).unwrap(),
            );
            println!("== {board} {menu} nodes {}", spot.tree.nodes.len());
            let mut base: Vec<f64> = vec![];
            for way in &ways {
                let w: Vec<f64> = way.split(':').map(|x| x.parse().unwrap()).collect();
                let mut s = Solver::with_storage(spot.clone(), Storage::F32);
                s.idle = Some(Box::new(Idle::new(
                    &s,
                    Rule {
                        from: w[0] as u32,
                        share: w[1] as f32,
                        max: w[2] == 1.0,
                        wait: w[3] as u32,
                        limit: w[4] as u32,
                        half: w[5] == 1.0,
                        flat: w[6] == 1.0,
                        terminals: w[7] == 1.0,
                        gain: w[8] as f32,
                    },
                )));
                let mut line = format!("  {way:36}");
                let mut k = 0;
                for i in 1..=max {
                    s.iterate_idle();
                    if i % 10 == 0 {
                        let pct = s.exploitability() / spot.tree.config.starting_pot * 100.0;
                        while k < targets.len() && pct <= targets[k] {
                            let v = &s.idle.as_ref().unwrap().visits;
                            let v: Vec<f64> =
                                v.iter().map(|x| x.load(Ordering::Relaxed) as f64).collect();
                            let cost = v[0] + 0.5 * v[2] + 1.5 * v[3];
                            if base.len() == k {
                                base.push(cost);
                            }
                            line += &format!(
                                " | {}%: {i:3} rounds work {:.2}",
                                targets[k],
                                cost / base[k]
                            );
                            k += 1;
                        }
                        if k == targets.len() {
                            break;
                        }
                    }
                }
                let edges: usize = spot
                    .tree
                    .nodes
                    .iter()
                    .filter(|n| n.kind == 0)
                    .map(|n| n.num_children as usize)
                    .sum();
                let l = s.idle.as_ref().unwrap();
                println!(
                    "{line} | most ready {:.3} saves {:.3} skips {:.3} of edge visits",
                    l.most as f64 / edges as f64,
                    l.saves.load(Ordering::Relaxed) as f64
                        / (l.visits
                            .iter()
                            .map(|v| v.load(Ordering::Relaxed))
                            .sum::<u64>() as f64),
                    l.skips.load(Ordering::Relaxed) as f64
                        / (l.visits
                            .iter()
                            .map(|v| v.load(Ordering::Relaxed))
                            .sum::<u64>() as f64)
                );
            }
        }
    }
}
