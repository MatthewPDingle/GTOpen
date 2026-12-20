//! How a game's preflop play changes when the flops three players see are
//! priced with the three-player leaf net (tools/leafnet3) instead of a
//! check-down.
//!
//!   multiway_shape GAME ROUNDS [NET.bin] [--out FILE.json] [--save STEM]
//!
//! GAME is a Preflop Lab game, either its settings as JSON or a saved game
//! (only the settings are used; the game is solved again). It is solved on
//! the CPU for ROUNDS rounds without the net and, when a net is named,
//! again with it. Printed side by side: how often each seat folds, calls
//! and raises by kind of spot (cold calls, overcalls and squeezes are the
//! rows "facing an open" and "facing an open and a caller"), how often a
//! hand sees a flop heads-up or three-way, and each seat's value.
//! `--save STEM` keeps the solved games as STEM-plain.gtop and, with a net,
//! STEM-net.gtop (for `solve-cli datagen leaves3`: the ranges each solve
//! brings to its three-player flops).
use solver::preflop::{
    equity::EquityTable,
    leaf3::LeafNet3,
    shape::{Shape, SPOTS},
    PreflopConfig, PreflopSolver,
};
use std::{sync::Arc, time::Instant};

struct Solved {
    shape: Shape,
    gaps: Vec<f64>,
    evs: Vec<f64>,
    seconds: f64,
    /// Reach-weighted mean and largest size of the net's correction, as a
    /// share of the pot (with the net only).
    correction: Option<(f64, f64, usize)>,
}

fn solve(
    cfg: &PreflopConfig,
    eq: &Arc<EquityTable>,
    rounds: u32,
    net: Option<&Arc<LeafNet3>>,
    save: Option<String>,
) -> Solved {
    let mut s = PreflopSolver::new(cfg.clone(), eq.clone()).unwrap_or_else(|e| fail(e));
    if let Some(net) = net {
        s.install_leaf3_net(net.clone()).unwrap_or_else(|e| fail(e));
    }
    let started = Instant::now();
    for i in 1..=rounds {
        s.iterate();
        if i % 100 == 0 {
            eprintln!(
                "  round {i} of {rounds}, {:.0} s",
                started.elapsed().as_secs_f64()
            );
        }
    }
    s.leaf_settle(false);
    let correction = s
        .refresh_leaf3_values()
        .map(|r| (r.mean_abs, r.max_abs, r.priced));
    let (gaps, evs) = s.gaps_and_evs();
    if let Some(file) = save {
        s.save_game(&file)
            .unwrap_or_else(|e| fail(format!("{file}: {e}")));
        eprintln!("  saved {file}");
    }
    Solved {
        shape: s.shape(),
        gaps,
        evs,
        seconds: started.elapsed().as_secs_f64(),
        correction,
    }
}

fn fail(message: String) -> ! {
    eprintln!("{message}");
    std::process::exit(1)
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let out = args.iter().position(|a| a == "--out").map(|i| {
        if i + 1 >= args.len() {
            fail("--out needs a file name".into());
        }
        let file = args.remove(i + 1);
        args.remove(i);
        file
    });
    let save = args.iter().position(|a| a == "--save").map(|i| {
        if i + 1 >= args.len() {
            fail("--save needs a file name stem".into());
        }
        let stem = args.remove(i + 1);
        args.remove(i);
        stem
    });
    if args.len() < 2 || args.len() > 3 {
        fail("usage: multiway_shape GAME ROUNDS [NET.bin] [--out FILE.json] [--save STEM]".into());
    }
    if std::env::var("LEAF_NET_3P").is_ok_and(|v| !v.trim().is_empty()) {
        fail("unset LEAF_NET_3P first: the net to compare is named on the command line".into());
    }
    let rounds: u32 = args[1]
        .parse()
        .unwrap_or_else(|_| fail(format!("ROUNDS: bad value {:?}", args[1])));
    let samples = std::env::var("PREFLOP_EQ_SAMPLES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(20_000);
    let eq = Arc::new(EquityTable::load_or_build(
        "cache/preflop_eq169.bin",
        samples,
    ));
    let bytes = std::fs::read(&args[0]).unwrap_or_else(|e| fail(format!("{}: {e}", args[0])));
    let cfg: PreflopConfig = match serde_json::from_slice(&bytes) {
        Ok(cfg) => cfg,
        Err(_) => {
            PreflopSolver::load_game(&args[0], eq.clone())
                .unwrap_or_else(|e| fail(format!("{}: {e}", args[0])))
                .cfg
        }
    };
    let net = args
        .get(2)
        .map(|p| Arc::new(LeafNet3::load(p).unwrap_or_else(|e| fail(format!("{p}: {e}")))));
    eprintln!("solving without the net");
    let plain = solve(
        &cfg,
        &eq,
        rounds,
        None,
        save.as_ref().map(|s| format!("{s}-plain.gtop")),
    );
    let with = net.as_ref().map(|net| {
        eprintln!("solving with the net");
        solve(
            &cfg,
            &eq,
            rounds,
            Some(net),
            save.as_ref().map(|s| format!("{s}-net.gtop")),
        )
    });

    let pct = |x: f64| format!("{:5.1}", 100.0 * x);
    println!(
        "{} seats, {rounds} rounds; shares in percent (fold / call or check / raise)",
        cfg.positions.len()
    );
    println!(
        "{:<36} {:>8}   {:<19}{}",
        "spot, seat",
        "comes up",
        "check-down",
        if with.is_some() {
            "   with the net"
        } else {
            ""
        }
    );
    for spot in SPOTS {
        let rows: Vec<_> = plain.shape.rows.iter().filter(|r| r.spot == spot).collect();
        if rows.is_empty() {
            continue;
        }
        println!("{spot}");
        for r in rows {
            let mut line = format!(
                "  {:<34} {:>8}   {} {} {}",
                r.seat,
                pct(r.weight),
                pct(r.fold),
                pct(r.call),
                pct(r.raise)
            );
            if let Some(w) = with.as_ref().and_then(|w| {
                w.shape
                    .rows
                    .iter()
                    .find(|x| x.spot == r.spot && x.seat == r.seat)
            }) {
                line.push_str(&format!(
                    "     {} {} {}",
                    pct(w.fold),
                    pct(w.call),
                    pct(w.raise)
                ));
            }
            println!("{line}");
        }
    }
    let flops = |s: &Solved| {
        format!(
            "no flop {}, heads-up {}, three-way {}, four or more {}",
            pct(s.shape.flops[0]),
            pct(s.shape.flops[1]),
            pct(s.shape.flops[2]),
            pct(s.shape.flops[3])
        )
    };
    let values = |s: &Solved| {
        cfg.positions
            .iter()
            .zip(&s.evs)
            .map(|(p, v)| format!("{p} {v:+.4}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    println!("how a hand ends, check-down: {}", flops(&plain));
    if let Some(w) = &with {
        println!("how a hand ends, with net:   {}", flops(w));
    }
    println!(
        "value per hand in bb, check-down: {} (left to gain {:.4}, {:.0} s)",
        values(&plain),
        plain.gaps.iter().sum::<f64>(),
        plain.seconds
    );
    if let Some(w) = &with {
        println!(
            "value per hand in bb, with net:   {} (left to gain {:.4}, {:.0} s)",
            values(w),
            w.gaps.iter().sum::<f64>(),
            w.seconds
        );
        if let Some((mean, max, priced)) = w.correction {
            println!(
                "the net moves a hand's value at a three-way flop by {:.1}% of the pot on average, {:.1}% at most ({priced} flops priced)",
                100.0 * mean,
                100.0 * max
            );
        }
    }
    if let Some(file) = out {
        let side = |s: &Solved| {
            serde_json::json!({"shape": s.shape, "gaps": s.gaps, "evs": s.evs, "seconds": s.seconds,
                               "correction": s.correction.map(|c| serde_json::json!({"mean": c.0, "max": c.1, "priced": c.2}))})
        };
        let report = serde_json::json!({
            "game": cfg, "rounds": rounds, "net": args.get(2),
            "check_down": side(&plain), "with_net": with.as_ref().map(side),
        });
        std::fs::write(&file, serde_json::to_vec_pretty(&report).unwrap())
            .unwrap_or_else(|e| fail(format!("{file}: {e}")));
    }
}
