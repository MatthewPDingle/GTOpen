//! WHY's words read over many real spots at once (tools/why_check): solves
//! the flops of a games list, deals hands into each and walks them through
//! the solve as My Hands does, and writes down what the check keeps (the
//! page turns it into the words a user reads) beside the numbers behind it,
//! holding by holding. The words can then be held against the cards, and
//! new rules tried on the same solves, without solving anything again.
//!
//!   WHY_GAMES=games.json WHY_SITUATIONS=saves/share/situations WHY_OUT=dir \
//!     cargo test --release -p server --features gpu why_check -- --ignored --nocapture
//!
//! `games.json` is a list of { key, board, sizes, hands, seed }: `key` names
//! a file of the situations folder (a flop the Preflop Lab exported), so no
//! range is ever written into the repository. Flops are solved in groups,
//! and the turn on the card (`solver::gpu_turn`) is held only while a group
//! is solved. In `dir`: `hands-<n>.json` (per game: the solve's numbers and
//! the hands), `raw-<n>.jsonl` (per comparison: every holding, see `Raw`)
//! and `share/inbox/*.ex` (each solve as SHARE SOLVES gives it to the pool).
//! A game that has its `hands-<n>.json` is not solved again.

use super::*;
use solver::datagen::Rng;

#[derive(Deserialize)]
struct Game {
    /// A file of the situations folder, without its extension.
    key: String,
    board: String,
    /// Bet sizes per street: [bet, raise] for whoever bets.
    sizes: [[String; 2]; 3],
    /// How many hands are dealt into the solve.
    hands: usize,
    seed: u64,
}

/// One comparison with everything it is made of. Whole numbers: shares in
/// millionths, run-outs in ten-thousandths, amounts in 1e-5 bb.
#[derive(Serialize)]
struct Raw<'a> {
    game: usize,
    hand: usize,
    /// Which decision of the hand, and the two actions compared.
    decision: usize,
    base: usize,
    target: usize,
    replies: Vec<&'a str>,
    /// Per piece of the other player's range: [first card, second card,
    /// 8 * made + draw, ahead 1 or level 2, share, wins, ties, then per
    /// ending of the base action how often and how much, and the same after
    /// each reply].
    pieces: Vec<Vec<i64>>,
}

fn range_text(w: &[f32]) -> String {
    let r = b"23456789TJQKA";
    let mut out = Vec::new();
    for (hi, lo, suited) in (0..13).flat_map(|h| {
        (0..=h).flat_map(move |l| {
            [(h, l, true), (h, l, false)]
                .into_iter()
                .skip(usize::from(l == h))
        })
    }) {
        let x = w[solver::preflop::equity::class_index(hi, lo, suited)];
        if x > 0.0 {
            let end = if hi == lo {
                ""
            } else if suited {
                "s"
            } else {
                "o"
            };
            out.push(format!(
                "{}{}{end}:{x}",
                r[hi as usize] as char, r[lo as usize] as char
            ));
        }
    }
    out.join(",")
}

fn spot_of(s: &solver::share::Situation, g: &Game) -> SpotRequest {
    let sizes: Vec<serde_json::Value> = g
        .sizes
        .iter()
        .map(|[bet, raise]| serde_json::json!({"bet": bet, "raise": raise, "donk": ""}))
        .collect();
    serde_json::from_value(serde_json::json!({
        "board": g.board,
        "range_oop": range_text(&s.range[0]),
        "range_ip": range_text(&s.range[1]),
        "starting_pot": s.pot_bb,
        "effective_stack": s.stack_bb,
        "rake_pct": s.rake_pct * 100.0,
        "rake_cap": s.rake_cap_bb,
        "allin_threshold": 67,
        "oop": sizes, "ip": sizes,
        "positions": s.seats,
    }))
    .unwrap()
}

/// An index drawn by weight, or None when nothing has any.
fn draw(rng: &mut Rng, w: impl Iterator<Item = f64> + Clone) -> Option<usize> {
    let all: f64 = w.clone().sum();
    if all <= 1e-12 {
        return None;
    }
    let mut x = rng.f64() * all;
    let mut last = None;
    for (i, w) in w.enumerate() {
        if w > 0.0 {
            last = Some(i);
            x -= w;
            if x < 0.0 {
                break;
            }
        }
    }
    last
}

/// A hand dealt from both ranges and played out by the solve, as a job of
/// the check. The user's seat now and then takes another action the range
/// takes too (one time in four), as a user would.
fn deal(
    solver: &Solver,
    spot: &SpotRequest,
    hero: usize,
    id: String,
    rng: &mut Rng,
) -> Option<HandJob> {
    let root = solver.node_view(&[]).ok()?;
    let mask = |h: &solver::query::HandView| (1u64 << h.c1) | (1u64 << h.c2);
    let mine = draw(rng, root.players[hero].hands.iter().map(|h| h.reach as f64))?;
    let held = mask(&root.players[hero].hands[mine]);
    let theirs = draw(
        rng,
        root.players[1 - hero].hands.iter().map(|h| {
            if mask(h) & held == 0 {
                h.reach as f64
            } else {
                0.0
            }
        }),
    )?;
    let combo: [(u8, u8); 2] = {
        let of = |p: usize, i: usize| {
            let h = &root.players[p].hands[i];
            (h.c1, h.c2)
        };
        let mut c = [of(hero, mine); 2];
        c[1 - hero] = of(1 - hero, theirs);
        c
    };
    let mut gone = held | mask(&root.players[1 - hero].hands[theirs]);
    for c in solver::cards::parse_cards(&spot.board).ok()? {
        gone |= 1 << c;
    }
    let (mut path, mut steps): (Vec<PathStep>, Vec<serde_json::Value>) = (vec![], vec![]);
    while let Ok(view) = solver.node_view(&path) {
        let Some(p) = view.player.map(|p| p as usize) else {
            // a card, or the end of the hand
            if view.board.len() >= 5 || view.node_type != "chance" {
                break;
            }
            let free: Vec<u8> = (0..52).filter(|c| gone & (1 << c) == 0).collect();
            let c = free[rng.below(free.len() as u64) as usize];
            gone |= 1 << c;
            let card = solver::cards::card_to_string(c);
            path.push(PathStep::Card { card: card.clone() });
            steps.push(serde_json::json!({"kind": "card", "card": card}));
            continue;
        };
        let freqs = range_freqs(&view);
        let solved = |a: usize| freqs[a] >= PLAYED as f64;
        let own = view.players[p]
            .hands
            .iter()
            .find(|h| same_combo((h.c1, h.c2), combo[p]))?;
        let mix = own.strategy.clone()?;
        let na = view.actions.len();
        let strays = p == hero && rng.f64() < 0.25;
        let a = draw(
            rng,
            (0..na).map(|a| match (solved(a), strays) {
                (false, _) => 0.0,
                (true, true) => 1.0,
                (true, false) => mix[a] as f64,
            }),
        )?;
        let act = &view.actions[a];
        steps.push(serde_json::json!({
            "kind": "action", "who": p, "action": act.kind, "to": act.amount,
        }));
        path.push(PathStep::Action { index: a });
        if act.kind == "fold" {
            break;
        }
    }
    let name =
        |c: (u8, u8)| solver::cards::card_to_string(c.0) + &solver::cards::card_to_string(c.1);
    serde_json::from_value(serde_json::json!({
        "id": id, "spot": spot, "hero": hero, "combo": name(combo[hero]), "steps": steps,
    }))
    .ok()
}

/// The numbers behind every comparison the walked hand keeps.
fn raw_of(
    solver: &Solver,
    job: &HandJob,
    game: usize,
    hand: usize,
    d: &serde_json::Value,
    k: usize,
    out: &mut String,
) {
    let path: Vec<PathStep> = serde_json::from_value(d["path"].clone()).unwrap();
    let cards = solver::cards::parse_cards(&job.combo).unwrap();
    let who = job.hero;
    let mine = solver.spot.hands[who]
        .iter()
        .position(|h| same_combo((h.c1, h.c2), (cards[0], cards[1])))
        .unwrap();
    let board: String = d["board"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    let board = solver::cards::parse_cards(&board).unwrap();
    let hands = &solver.spot.hands[1 - who];
    let kinds: Vec<u16> = hands
        .iter()
        .map(|h| kind_of(&board, h.c1, h.c2, false))
        .collect();
    for w in d["whys"].as_array().unwrap() {
        let (base, target) = (
            w["base"].as_u64().unwrap() as usize,
            w["target"].as_u64().unwrap() as usize,
        );
        let plan = solver
            .reasons_plan(&path, Some(base), Some(target))
            .unwrap();
        let (_, against) = solver
            .reasons_one(&plan, mine, &vec![0; hands.len()])
            .unwrap();
        let int = |x: f64, by: f64| (x * by).round() as i64;
        let ends = |e: &solver::best_response::Ends| -> Vec<i64> {
            e.iter()
                .flat_map(|x| [int(x[0], 1e6), int(x[1], 1e5)])
                .collect()
        };
        let pieces = against
            .iter()
            .filter(|a| a.share > 1e-7)
            .map(|a| {
                let h = &hands[a.hand as usize];
                let side = if a.level { 2 } else { i64::from(a.ahead) };
                let mut row = vec![
                    h.c1 as i64,
                    h.c2 as i64,
                    kinds[a.hand as usize] as i64,
                    side,
                    int(a.share as f64, 1e6),
                    int(a.wins as f64, 1e4),
                    int(a.ties as f64, 1e4),
                    a.piece as i64,
                ];
                row.extend(ends(&a.base));
                row.extend(a.after.iter().flat_map(ends));
                row
            })
            .collect();
        let raw = Raw {
            game,
            hand,
            decision: k,
            base,
            target,
            replies: plan.reply_kinds(),
            pieces,
        };
        out.push_str(&serde_json::to_string(&raw).unwrap());
        out.push('\n');
    }
}

#[test]
#[ignore = "solves the flops of a games list; see the notes on top"]
fn why_check() {
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("{k} is not set"));
    let games: Vec<Game> =
        serde_json::from_str(&std::fs::read_to_string(env("WHY_GAMES")).unwrap()).unwrap();
    let (from, out) = (
        std::path::PathBuf::from(env("WHY_SITUATIONS")),
        std::path::PathBuf::from(env("WHY_OUT")),
    );
    let group: usize = std::env::var("WHY_GROUP")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8);
    let gpu_only = cfg!(feature = "card") && std::env::var("WHY_CPU").is_err();
    let share_dir = out.join("share");
    std::fs::create_dir_all(share_dir.join("situations")).unwrap();
    std::fs::create_dir_all(share_dir.join("inbox")).unwrap();
    std::fs::write(
        share_dir.join("settings.json"),
        r#"{"on":true,"postflop":true,"reports":false,"hands":false}"#,
    )
    .unwrap();
    let shared = share::ShareState::at(share_dir.clone(), String::new());
    let stop = AtomicBool::new(false);
    let check = Check {
        stop: &stop,
        max_iterations: 600,
        target: 0.3,
        cap_mb: 12_000.0,
        gpu_only,
        share: &shared,
        seen: &|_, _| {},
        batch: None,
    };
    let todo: Vec<usize> = (0..games.len())
        .filter(|n| !out.join(format!("hands-{n}.json")).exists())
        .collect();
    let t0 = std::time::Instant::now();
    for some in todo.chunks(group) {
        let ready: Vec<_> = some
            .iter()
            .filter_map(|&n| {
                let g = &games[n];
                let file = format!("{}.json", g.key);
                std::fs::copy(from.join(&file), share_dir.join("situations").join(&file)).unwrap();
                let s: solver::share::Situation = read_json(&from.join(&file))
                    .and_then(|v| serde_json::from_value(v).ok())
                    .unwrap();
                let spot = spot_of(&s, g);
                let job: HandJob = serde_json::from_value(serde_json::json!({
                    "id": n.to_string(), "spot": spot, "hero": 0, "combo": "", "steps": [],
                }))
                .unwrap();
                match set_up_job(&check, &job) {
                    Ok(flop) => Some((n, s, spot, flop)),
                    Err(JobErr::Failed(e) | JobErr::Left(e) | JobErr::NoCard(e)) => {
                        eprintln!("{n}: {e}");
                        None
                    }
                    Err(JobErr::Stopped) => None,
                }
            })
            .collect();
        let turn = gpu_only.then(solver::gpu_turn::take);
        let t1 = std::time::Instant::now();
        let solved: Vec<_> = ready
            .into_iter()
            .filter_map(|(n, s, spot, flop)| match solve_job(&check, flop) {
                Ok(flop) => Some((n, s, spot, flop)),
                Err(JobErr::Failed(e) | JobErr::Left(e) | JobErr::NoCard(e)) => {
                    eprintln!("{n}: {e}");
                    None
                }
                Err(JobErr::Stopped) => None,
            })
            .collect();
        drop(turn);
        eprintln!(
            "{} solved in {:.0} s",
            solved.len(),
            t1.elapsed().as_secs_f64()
        );
        for (n, s, spot, flop) in solved {
            let g = &games[n];
            let (iterations, pct, engine) = flop.solved.unwrap();
            let mut solver = flop.solver;
            solver.ensure_symmetric();
            share::offer_solved(
                &shared,
                share::Finished {
                    solver: &solver,
                    view: None,
                    iterations,
                    exploit_pct: pct,
                    seconds: flop.seconds,
                    source: "postflop",
                    lab: None,
                },
            );
            let mut rng = Rng::new(g.seed);
            let (mut hands, mut raw) = (Vec::new(), String::new());
            for tries in 0..20 * g.hands {
                if hands.len() >= g.hands {
                    break;
                }
                let Some(job) = deal(
                    &solver,
                    &spot,
                    tries % 2,
                    format!("{n}-{}", hands.len()),
                    &mut rng,
                ) else {
                    continue;
                };
                let walked = walk_hand(&mut solver, &job, pct, &stop, None)
                    .unwrap()
                    .unwrap();
                let explained =
                    |d: &serde_json::Value| d["whys"].as_array().is_some_and(|w| !w.is_empty());
                if !walked.decisions.iter().any(explained) {
                    continue;
                }
                assert_eq!(walked.aside_rounds, 0, "the solve is left as it is");
                for (k, d) in walked.decisions.iter().enumerate() {
                    raw_of(&solver, &job, n, hands.len(), d, k, &mut raw);
                }
                hands.push(serde_json::json!({
                    "id": job.id, "hero": job.hero, "combo": job.combo,
                    "decisions": walked.decisions, "cut": walked.cut,
                }));
            }
            let doc = serde_json::json!({
                "game": n, "key": g.key, "board": g.board, "sizes": g.sizes,
                "pot_type": s.pot_type, "seats": s.seats, "pot": s.pot_bb, "stack": s.stack_bb,
                "iterations": iterations, "exploit_pct": pct, "engine": engine, "seconds": flop.seconds,
                "nodes": solver.spot.tree.nodes.len(), "hands": hands,
            });
            std::fs::write(out.join(format!("raw-{n}.jsonl")), raw).unwrap();
            write_atomic(&out.join(format!("hands-{n}.json")), &doc).unwrap();
            eprintln!(
                "{n} {} {} {} {:.0} s, {iterations} rounds, {pct:.2}%, {} hands, {:.0} s in all",
                s.pot_type,
                s.seats.join("-"),
                g.board,
                flop.seconds,
                hands.len(),
                t0.elapsed().as_secs_f64()
            );
        }
    }
}
