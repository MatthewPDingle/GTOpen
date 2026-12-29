//! How a game's preflop play changes when the flops three players see are
//! priced with the three-player leaf net (tools/leafnet3) instead of a
//! check-down.
//!
//!   multiway_shape GAME ROUNDS [NET.bin] [--out FILE.json] [--save STEM] [--gpu MB]
//!
//! GAME is a Preflop Lab game, either its settings as JSON or a saved game
//! (only the settings are used; the game is solved again). It is solved on
//! the CPU for ROUNDS rounds without the net and, when a net is named,
//! again with it. NET is a net file or a shipped net's name ("v1"); without
//! it the game's own net is used, if its settings name one (`leaf_net_3p`).
//! Printed side by side: how often each seat folds, calls
//! and raises by kind of spot (cold calls, overcalls and squeezes are the
//! rows "facing an open" and "facing an open and a caller"), how often a
//! hand sees a flop heads-up or three-way, and each seat's value.
//! In a game with tournament payouts the net compared is the payout net
//! (`leaf_net_icm`, tools/leafnet/money.py) instead: the first solve prices
//! flops with the plain rule, the second with the net.
//! `--save STEM` keeps the solved games as STEM-plain.gtop and, with a net,
//! STEM-net.gtop (for `solve-cli datagen leaves3`: the ranges each solve
//! brings to its three-player flops). `--gpu MB` (a build with the `gpu`
//! feature) solves on the graphics card within MB of its memory, the way the
//! app does, with every sample deal in every round; the last check of values
//! is on the CPU either way.
use solver::preflop::{
    equity::EquityTable,
    leaf3::{shipped3, LeafNet3},
    leaf_icm::{shipped_icm, PayoutNet},
    shape::{Shape, SPOTS},
    PreflopConfig, PreflopSolver,
};
use std::{sync::Arc, time::Instant};

/// The net to compare, from a file.
enum Net {
    ThreePlayer(Arc<LeafNet3>),
    Payout(Arc<PayoutNet>),
}

struct Solved {
    shape: Shape,
    gaps: Vec<f64>,
    evs: Vec<f64>,
    /// The rounds alone, without the wait for the card.
    seconds: f64,
    /// Reach-weighted mean and largest size of the net's correction, as a
    /// share of the pot, the flops priced, and the reach-weighted share of
    /// hands whose correction was cut at the limit (with the net only).
    correction: Option<(f64, f64, usize, f64)>,
}

fn solve(
    cfg: &PreflopConfig,
    eq: &Arc<EquityTable>,
    rounds: u32,
    net: Option<&Net>,
    save: Option<String>,
    gpu_mb: Option<u64>,
) -> Solved {
    let mut s = PreflopSolver::new(cfg.clone(), eq.clone()).unwrap_or_else(|e| fail(e));
    match net {
        Some(Net::ThreePlayer(net)) => s.install_leaf3_net(net.clone()),
        Some(Net::Payout(net)) => s.install_payout_net(net.clone()),
        None => Ok(()),
    }
    .unwrap_or_else(|e| fail(e));
    // the card is shared: hold it for the rounds, not for the checks after them
    let turn = gpu_mb.map(|_| solver::gpu_turn::take());
    let started = Instant::now();
    let progress = |i: u32| {
        if i.is_multiple_of(100) {
            eprintln!(
                "  round {i} of {rounds}, {:.0} s",
                started.elapsed().as_secs_f64()
            );
        }
    };
    match gpu_mb {
        Some(mb) => run_gpu(&mut s, rounds, mb, progress).unwrap_or_else(|e| fail(e)),
        None => {
            for i in 1..=rounds {
                s.iterate();
                progress(i);
            }
        }
    }
    let seconds = started.elapsed().as_secs_f64();
    drop(turn);
    s.leaf_settle(false);
    let correction = s
        .refresh_leaf3_values()
        .map(|r| (r.mean_abs, r.max_abs, r.priced, r.cut));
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
        seconds,
        correction,
    }
}

/// The rounds on the graphics card, as the server's solve loop runs them:
/// each learned net is refreshed on the device when it can be, and on the host
/// from a download of the solve when not. Leaves the host holding the device's last round.
#[cfg(feature = "card")]
fn run_gpu(
    s: &mut PreflopSolver,
    rounds: u32,
    budget_mb: u64,
    progress: impl Fn(u32),
) -> Result<(), String> {
    let (mut g, selection) = solver::preflop::gpu::PreflopGpu::new_throughput(s, budget_mb)?;
    eprintln!("  on the graphics card ({})", selection.mode);
    let mut round = s.iteration;
    let mut synced = true;
    for i in 1..=rounds {
        if !g.try_iterate_counter(&mut round, None)? {
            return Err("a round on the graphics card was cut short".into());
        }
        synced = false;
        if s.leaf_refresh_due(round) && !g.refresh_leaf_on_gpu(s, round)? {
            g.sync_to_cpu(s)?;
            s.iteration = round;
            synced = true;
            s.refresh_leaf_values();
            g.upload_leaf_corr(s)?;
        }
        if g.has_leaf3() && s.leaf3_refresh_due(round) && !g.refresh_leaf3_on_gpu(s, round)? {
            if !synced {
                g.sync_to_cpu(s)?;
                g.sync_leaf_corr_to_cpu(s)?;
                s.iteration = round;
                synced = true;
            }
            s.refresh_leaf3_values();
            g.upload_leaf3_corr(s)?;
        }
        progress(i);
    }
    if !synced {
        g.sync_to_cpu(s)?;
        g.sync_leaf_corr_to_cpu(s)?;
        s.iteration = round;
    }
    Ok(())
}

#[cfg(not(feature = "card"))]
fn run_gpu(
    _s: &mut PreflopSolver,
    _rounds: u32,
    _budget_mb: u64,
    _progress: impl Fn(u32),
) -> Result<(), String> {
    Err("--gpu needs a build with the gpu feature (cargo run --features gpu ...)".into())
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
    let gpu_mb = args.iter().position(|a| a == "--gpu").map(|i| {
        let mb = args
            .get(i + 1)
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&mb| mb > 0)
            .unwrap_or_else(|| fail("--gpu needs the card memory to use, in MB".into()));
        args.drain(i..i + 2);
        mb
    });
    if args.len() < 2 || args.len() > 3 {
        fail(
            "usage: multiway_shape GAME ROUNDS [NET.bin] [--out FILE.json] [--save STEM] [--gpu MB]"
                .into(),
        );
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
    let mut cfg: PreflopConfig = match serde_json::from_slice(&bytes) {
        Ok(cfg) => cfg,
        Err(_) => {
            PreflopSolver::load_game(&args[0], eq.clone())
                .unwrap_or_else(|e| fail(format!("{}: {e}", args[0])))
                .cfg
        }
    };
    // the first solve is always the plain one, whatever the game names
    let payouts = cfg.icm.is_some();
    let own = if payouts {
        cfg.leaf_net_icm.take()
    } else {
        cfg.leaf_net_3p.take()
    };
    let shipped = |p: &str| {
        if payouts {
            shipped_icm(p).is_ok()
        } else {
            shipped3(p).is_ok()
        }
    };
    // a shipped net goes into the settings, so the game is built and saved as the app would
    let (file, name) = match args.get(2) {
        Some(p) if shipped(p) => (None, Some(p.clone())),
        Some(p) => {
            let net = if payouts {
                PayoutNet::load(p).map(|n| Net::Payout(Arc::new(n)))
            } else {
                LeafNet3::load(p).map(|n| Net::ThreePlayer(Arc::new(n)))
            };
            (
                Some(net.unwrap_or_else(|e| fail(format!("{p}: {e}")))),
                None,
            )
        }
        None => (None, own),
    };
    let mut with_cfg = cfg.clone();
    if payouts {
        with_cfg.leaf_net_icm = name.clone();
    } else {
        with_cfg.leaf_net_3p = name.clone();
    }
    let plain_name = if payouts { "plain rule" } else { "check-down" };
    eprintln!("solving without the net");
    let plain = solve(
        &cfg,
        &eq,
        rounds,
        None,
        save.as_ref().map(|s| format!("{s}-plain.gtop")),
        gpu_mb,
    );
    let with = (file.is_some() || name.is_some()).then(|| {
        eprintln!("solving with the net");
        solve(
            &with_cfg,
            &eq,
            rounds,
            file.as_ref(),
            save.as_ref().map(|s| format!("{s}-net.gtop")),
            gpu_mb,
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
        plain_name,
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
    println!("how a hand ends, {plain_name}: {}", flops(&plain));
    if let Some(w) = &with {
        println!("how a hand ends, with net:   {}", flops(w));
    }
    println!(
        "value per hand in bb, {plain_name}: {} (left to gain {:.4}, {:.0} s)",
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
        if let Some((mean, max, priced, cut)) = w.correction {
            println!(
                "the net moves a hand's value at a three-way flop by {:.1}% of the pot on average, {:.1}% at most ({priced} flops priced)",
                100.0 * mean,
                100.0 * max
            );
            println!(
                "cut at the limit of 100% of the pot: {:.3}% of the hands at those flops, by how often they get there",
                100.0 * cut
            );
        }
    }
    if let Some(file) = out {
        let side = |s: &Solved| {
            serde_json::json!({"shape": s.shape, "gaps": s.gaps, "evs": s.evs, "seconds": s.seconds,
                               "correction": s.correction.map(|c| serde_json::json!({"mean": c.0, "max": c.1, "priced": c.2, "cut": c.3}))})
        };
        let report = serde_json::json!({
            "game": cfg, "rounds": rounds, "net": args.get(2).or(name.as_ref()), "gpu_mb": gpu_mb,
            "check_down": side(&plain), "with_net": with.as_ref().map(side),
        });
        std::fs::write(&file, serde_json::to_vec_pretty(&report).unwrap())
            .unwrap_or_else(|e| fail(format!("{file}: {e}")));
    }
}
