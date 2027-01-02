//! The Preflop Lab on the graphics card and on the CPU, over random games: from
//! the same strategies one round must do the same sums on both, and both must
//! measure the same accuracy. Everything the Lab offers comes together here in
//! ways the tests with chosen games never try.
//!
//!     SOLVER_RANDOM=300 cargo test --release -p solver --features gpu --test random_preflop -- --ignored --nocapture
//!
//! `rocm` for AMD. A game that goes wrong is printed with its number;
//! SOLVER_RANDOM_FROM=number SOLVER_RANDOM=1 plays it alone.
#![cfg(feature = "card")]

mod dice;

use std::sync::{Arc, OnceLock};

use dice::{apart, far, play_all, side_game, Dice};
use serde_json::{json, Value};
use solver::{
    preflop::{
        archetypes, contextual,
        equity::{EquityTable, NUM_CLASSES},
        estimate_tree,
        gpu::{minimum_need_mb, PreflopGpu},
        BucketPolicy, FrequencyLock, PreflopSolver, ProfileResponse, SeatProfile, NUM_BUCKETS,
    },
    side_game::SideGame,
    warm::WARM_CLOCK,
};

fn equities() -> Arc<EquityTable> {
    static TABLE: OnceLock<Arc<EquityTable>> = OnceLock::new();
    TABLE
        .get_or_init(|| Arc::new(EquityTable::build(2000)))
        .clone()
}

/// The game on the graphics card, in one of the plans there are for more and for
/// less memory.
fn on_card(s: &PreflopSolver, d: &mut Dice) -> Result<(PreflopGpu, &'static str), String> {
    /// MB: more than any of the games takes.
    const ROOM: u64 = 4_000;
    Ok(match d.below(5) {
        0 | 1 => (PreflopGpu::new_throughput(s, ROOM)?.0, "as the app does"),
        2 => {
            let least = minimum_need_mb(s).ceil() as u64 + 1;
            (PreflopGpu::new_throughput(s, least)?.0, "in little memory")
        }
        // (an old save's product is for one piece only)
        3 => (PreflopGpu::new(s, ROOM)?, "plain"),
        _ if s.multiway_equity_model() == "legacy_product" => (PreflopGpu::new(s, ROOM)?, "plain"),
        _ => {
            let parts = Some(1 + d.below(6));
            (
                PreflopGpu::new_large_pinned(s, ROOM, parts, None)?,
                "in parts",
            )
        }
    })
}

/// A game, not always one the Lab would build.
fn settings(d: &mut Dice) -> Value {
    let n = d.pick(&[2, 2, 2, 3, 3, 3, 3, 4, 4, 5, 6, 8, 9]);
    let few = n <= 3;
    let mut posts = vec![0.0; n];
    posts[n - 2] = d.pick(&[0.5, 0.5, 0.5, 0.4, 1.0, 0.0]);
    posts[n - 1] = 1.0;
    let stack = d.pick(&[4.0, 8.0, 15.0, 25.0, 40.0, 100.0, 200.0]);
    let mut opens = d.pick(&[vec![], vec![2.0], vec![2.5], vec![3.0], vec![2.2, 3.5]]);
    let mut game = json!({
        "positions": (1..=n).map(|seat| format!("P{seat}")).collect::<Vec<_>>(),
        "stack": stack,
        "limp": d.chance(0.5),
        "raise_mults": d.pick(&[vec![3.0], vec![2.5], vec![2.5, 4.0], vec![]]),
        "max_raises": 1 + d.below(if few { 4 } else { 2 }),
        "add_allin": d.chance(0.5),
        "allin_threshold": d.pick(&[0.3, 0.6, 0.85, 1.0]),
        "ante": if d.chance(0.3) { d.pick(&[0.1, 0.125, 0.5, 1.0]) } else { 0.0 },
        "bb_ante": if d.chance(0.2) { 1.0 } else { 0.0 },
        "card_removal": d.chance(0.5),
        "no_flop_no_drop": d.chance(0.6),
        "rake_threebet": d.chance(0.3),
        "limper_extra": if d.chance(0.3) { 1.0 } else { 0.0 },
        "caller_extra": if d.chance(0.3) { d.pick(&[0.5, 1.0]) } else { 0.0 },
    });
    if n >= 4 && d.chance(0.15) {
        let seat = 1 + d.below(n - 3);
        posts[seat] = 2.0;
        game["straddle"] = json!({"seats": [seat], "utg_first": d.chance(0.5)});
        opens.iter_mut().for_each(|to| *to *= 2.0);
    } else if n >= 3 && d.chance(0.1) {
        posts[0] = 2.0;
        game["utg_straddle"] = json!(true);
        opens.iter_mut().for_each(|to| *to *= 2.0);
    }
    opens.retain(|to| *to <= stack);
    let uneven = d.chance(0.35);
    if uneven {
        let deepest = d.below(n);
        let of = |d: &mut Dice, seat: usize| match seat == deepest {
            true => stack,
            false => d.tenth(2.5, stack),
        };
        game["stacks"] = json!((0..n).map(|seat| of(d, seat)).collect::<Vec<f64>>());
    }
    for (name, share) in [("raise_mults_oop", 0.2), ("fourbet_mults", 0.2)] {
        if d.chance(share) {
            game[name] = json!([d.pick(&[2.2, 3.5, 4.0])]);
        }
    }
    if d.chance(0.1) {
        game["fourbet_mults_oop"] = json!([2.6]);
    }
    if d.chance(0.1) {
        game["call_only_seats"] = json!([d.below(n)]);
    }
    if d.chance(0.1) && stack >= 8.0 {
        let own = |d: &mut Dice| d.pick(&[vec![], vec![4.0], vec![5.0, 7.0]]);
        game["open_raises_by_seat"] = json!((0..n).map(|_| own(d)).collect::<Vec<_>>());
    }
    let prizes = d.chance(0.3);
    if prizes {
        let mut icm = json!({"payouts": d.pick(&[
            vec![50.0, 30.0, 20.0],
            vec![100.0],
            vec![40.0, 25.0, 15.0, 10.0, 10.0],
        ])});
        if d.chance(0.5) {
            icm["field"] = json!(d.pick(&[vec![12.0], vec![30.0, 60.0]]));
        }
        if d.chance(0.3) {
            icm["field_groups"] = json!([{"stack": 18.0, "count": 5}, {"stack": 45.0, "count": 9}]);
        }
        if d.chance(0.3) {
            icm["stack_off"] = json!(d.pick(&[0.0, 1.0]));
        }
        if d.chance(0.5) {
            icm["stack_off_3p"] = json!(0.2);
        }
        if d.chance(0.4) {
            icm["bounties"] = json!({
                "seats": (0..n).map(|_| d.tenth(0.0, 25.0)).collect::<Vec<f64>>(),
                "elsewhere": d.pick(&[0.0, 10.0]), "paid": d.pick(&[0.5, 1.0]),
            });
        }
        game["icm"] = icm;
    } else {
        if d.chance(0.6) {
            game["rake_pct"] = json!(d.pick(&[2.5, 5.0, 10.0]));
            game["rake_cap"] = json!(d.pick(&[0.0, 0.5, 3.0]));
        }
        if d.chance(0.1) {
            game["splash"] = json!(d.pick(&[2.0, 10.0]));
        }
    }
    let realization = d.pick(&["raw", "static", "balanced", "balanced", "calibrated"]);
    if d.chance(0.4) {
        game["realization"] = json!("leafnet");
        game["leaf_net"] = json!(d.pick(&["v4", "v4", "v3", "v1"]));
        if d.chance(0.7) {
            game["leaf_net_3p"] = json!("v1");
        }
        if prizes && d.chance(0.7) {
            game["leaf_net_icm"] = json!("v1");
        }
    } else {
        game["realization"] = json!(realization);
    }
    game["posts"] = json!(posts);
    game["open_raises"] = json!(opens);
    game
}

/// The side game of game `number`, if it has one. The Lab has a kind that no flop
/// has: about one in four of them is seven-deuce, thrown apart as well.
fn lab_side_game(number: u64, seats: usize) -> Option<SideGame> {
    let other = side_game(number, seats)?;
    let mut d = Dice::new(number ^ 72 << 40);
    Some(match d.chance(0.25) {
        true => SideGame::SevenDeuce {
            amount: d.tenth(0.5, 20.0),
            suited: d.chance(0.5),
            everyone: d.chance(0.5),
        },
        false => other,
    })
}

/// The seats of game `number` that may not limp and those that may not cold
/// call, thrown apart like the side game.
fn calls_off(number: u64, seats: usize) -> [Vec<usize>; 2] {
    let mut d = Dice::new(number ^ 73 << 40);
    [0, 1].map(|_| match d.chance(0.3) {
        true => (0..seats).filter(|_| d.chance(0.5)).collect(),
        false => Vec::new(),
    })
}

fn policy(d: &mut Dice) -> BucketPolicy {
    let mut hands = |most: f64| -> Vec<f32> {
        let level = most * d.share();
        (0..NUM_CLASSES)
            .map(|_| (level * d.share()) as f32)
            .collect()
    };
    BucketPolicy {
        call: hands(1.0),
        raise: hands(0.5),
        jam: hands(0.1),
        raise_multiples: Vec::new(),
        raise_sizes: Vec::new(),
        raise_size: d.pick(&["min", "max"]).into(),
    }
}

/// A player model for a seat: one of the known kinds, or any.
fn model(s: &PreflopSolver, seat: usize, d: &mut Dice) -> Option<SeatProfile> {
    let mut model = match d.chance(0.6) {
        true => {
            let (name, stats) = d.pick(&archetypes());
            s.generate_profile(seat, &stats, name).ok()?.0
        }
        false => SeatProfile {
            name: "any".into(),
            buckets: (0..NUM_BUCKETS)
                .map(|_| d.chance(0.5).then(|| policy(d)))
                .collect(),
            vs_raise_bands: d.chance(0.3).then(|| vec![(4.0, policy(d))]),
            postflop: None,
            limp_defense: d.chance(0.3).then(|| policy(d)),
            response: None,
        },
    };
    if d.chance(0.3) {
        model.response = Some(ProfileResponse {
            adaptive_from: d.chance(0.5).then_some(0.25),
            contextual_reraise: d.chance(0.5).then(|| contextual::MODEL_ID.into()),
            cold_reraise: d.chance(0.3).then(|| policy(d)),
            limp_unopened: d.chance(0.3).then(|| policy(d)),
            ..Default::default()
        });
    }
    Some(model)
}

fn rounds(s: &mut PreflopSolver, n: usize) {
    (0..n).for_each(|_| s.iterate());
}

/// What a user may do at the table: solve, give seats models or hold them, lock
/// spots, pick a hero. Whatever the Lab refuses is left out.
fn at_the_table(s: &mut PreflopSolver, d: &mut Dice) -> Vec<String> {
    let n = s.cfg.positions.len();
    let mut done = Vec::new();
    let lock = |s: &mut PreflopSolver, d: &mut Dice, done: &mut Vec<String>| {
        // walk down some way and lock where it ends
        let mut path = Vec::new();
        for _ in 0..d.below(6) {
            let (node, _) = s.walk(&path).unwrap();
            path.push(d.below(s.nodes[node].actions.len()));
            let (next, _) = s.walk(&path).unwrap();
            if s.nodes[next].kind != 0 {
                path.pop();
                break;
            }
        }
        let na = s.nodes[s.walk(&path).unwrap().0].actions.len();
        let shares = |d: &mut Dice, n: usize| -> Vec<f32> {
            (0..n).map(|_| d.share() as f32 + 1e-3).collect()
        };
        let to = |s: &mut PreflopSolver, lock| s.lock_point_frequencies(&path, lock);
        let (what, held) = match d.below(6) {
            0 => ("as played", s.lock_point(&path, None)),
            1 => {
                let freqs = shares(d, na);
                ("shifted", to(s, FrequencyLock::Scale { freqs }))
            }
            2 => {
                let freqs = shares(d, na);
                ("fitted", to(s, FrequencyLock::LeastLoss { freqs }))
            }
            3 => {
                let hands = (0..1 + d.below(20)).map(|_| d.below(NUM_CLASSES)).collect();
                let freqs = shares(d, na);
                ("hands", to(s, FrequencyLock::Hands { hands, freqs }))
            }
            4 => {
                let every = shares(d, na * NUM_CLASSES);
                ("hand by hand", s.lock_point_strategy(&path, every))
            }
            _ => ("a policy", s.lock_point(&path, Some(policy(d)))),
        };
        if held.is_ok() {
            done.push(format!("lock ({what}) at {path:?}"));
        }
    };
    // (a solve that has more rounds behind it goes on from fewer after a lock)
    let long = s.nodes.len() < 150 && d.chance(0.3);
    rounds(s, d.below(6) + if long { WARM_CLOCK as usize } else { 0 });
    if d.chance(0.2) {
        lock(s, d, &mut done);
    }
    if d.chance(0.5) {
        let with_models = d.chance(0.7);
        let models: Vec<_> = (0..n)
            .map(|seat| match with_models && d.chance(0.5) {
                true => model(s, seat, d),
                false => None,
            })
            .collect();
        let held: Vec<_> = (0..n).map(|_| d.chance(0.25)).collect();
        let said = format!(
            "models {:?}, held {held:?}",
            models.iter().map(Option::is_some).collect::<Vec<_>>()
        );
        if s.set_table(held, models).is_ok() {
            done.push(said);
        }
        rounds(s, 1 + d.below(4));
    }
    for _ in 0..d.pick(&[0, 0, 1, 3]) {
        lock(s, d, &mut done);
    }
    if d.chance(0.3) {
        let hero = d.below(n);
        if s.set_hero(Some(hero)).is_ok() {
            done.push(format!("hero {hero}"));
        }
        if d.chance(0.6) {
            let trust = d.pick(&[0.0, 0.3, 0.8, 1.0]);
            s.set_trust(Some(trust)).unwrap();
            done.push(format!("trust {trust}"));
        }
        if d.chance(0.3) {
            lock(s, d, &mut done);
        }
    }
    if d.chance(0.3) && s.restart_after_locks().is_some() {
        done.push("counted anew".into());
    }
    // (nothing is measured under the trust dial before a round)
    rounds(s, d.below(4) + s.trust().is_some() as usize);
    done.push(format!("round {}", s.iteration));
    done
}

/// What the seats under the trust dial learn, if there are any.
fn learners(s: &PreflopSolver) -> Vec<f32> {
    let nodes = (0..s.nodes.len()).filter(|&i| s.nodes[i].kind == 0);
    nodes.flat_map(|i| s.free_strategy(i)).flatten().collect()
}

fn play(number: u64) -> Result<String, String> {
    let mut d = Dice::new(number);
    // one that the CPU does a round of in a moment
    let mut game = loop {
        let mut game = settings(&mut d);
        let seats = game["posts"].as_array().unwrap().len();
        if let (None, Some(side)) = (game.get("icm"), lab_side_game(number, seats)) {
            game["side_game"] = json!(side);
        }
        // (thrown apart as well: the games keep their numbers)
        if game["card_removal"] == true && Dice::new(number ^ 73 << 40).chance(0.6) {
            game["folded_cards"] = json!(true);
        }
        let Ok(tree) = estimate_tree(&serde_json::from_value(game.clone()).unwrap()) else {
            continue;
        };
        let most = [0, 0, 2_000, 700, 500][seats.min(4)];
        if !tree.truncated && (3..=most).contains(&tree.nodes) {
            break game;
        }
    };
    // without some of its calls the tree is a smaller one, or none at all
    let [limps, cold] = calls_off(number, game["posts"].as_array().unwrap().len());
    let mut fewer = game.clone();
    fewer["no_limp_seats"] = json!(limps);
    fewer["no_cold_call_seats"] = json!(cold);
    let nodes = |game: &Value| {
        let tree = estimate_tree(&serde_json::from_value(game.clone()).unwrap());
        tree.map_or(0, |tree| tree.nodes)
    };
    let calls = (3..nodes(&game)).contains(&nodes(&fewer));
    if calls {
        game = fewer;
    }
    let mut many = d.pick(&[
        "three_way_table_v1",
        "three_way_table_v1",
        "coupled_deck_v1",
        "legacy_product",
    ]);
    // (an old save's product with blockers is left to the CPU)
    if game["card_removal"] == true && many == "legacy_product" {
        many = "three_way_table_v1";
    }
    let table = d.clone();
    let build = || -> Result<(PreflopSolver, String), String> {
        let config = serde_json::from_value(game.clone()).map_err(|e| e.to_string())?;
        let mut s = PreflopSolver::new(config, equities())?;
        // (an old save's product knows no prizes: such a game keeps a new one's)
        if s.set_multiway_equity_model(many).is_err() {
            s.set_multiway_equity_model("three_way_table_v1")?;
        }
        // `refresh` asks the nets, and takes what they say as it is
        s.set_leaf_schedule(u32::MAX, Some(1.0));
        let done = at_the_table(&mut s, &mut table.clone());
        s.refresh_leaf_values();
        s.refresh_leaf3_values();
        Ok((s, done.join(", ")))
    };
    let named = |what: String| format!("{what}\n  {game}\n  {many}");
    let (mut cpu, done) = build().map_err(named)?;
    let (mut host, _) = build().map_err(named)?;
    if cpu.arena_snapshot() != host.arena_snapshot() {
        return Err(named("the CPU does not repeat itself".into()));
    }
    // (both learn on every sample: on a share they read different ones)
    let (mut card, plan) = on_card(&host, &mut d).map_err(named)?;
    let named = |what: String| named(format!("{what}\n  {plan}; {done}"));
    // Float noise grows with the chips.
    let deep = cpu.cfg.stack.max(25.0) / 25.0;
    let mut measured = 0f64;
    let mut same_measure = |card: &mut PreflopGpu, s: &PreflopSolver, when: &str| {
        let ((g0, e0), (g1, e1)) = (s.gaps_and_evs(), card.gaps_and_evs()?);
        let most = far(&g0, &g1).max(far(&e0, &e1));
        measured = measured.max(most);
        // (prizes are many times the chips behind them)
        let largest = e0.iter().fold(0f64, |most, ev| most.max(ev.abs()));
        match most < (1e-4 * deep).max(1e-5 * largest) {
            true => Ok(()),
            false => Err(format!(
                "{when}: gaps {g0:.5?} and EVs {e0:.5?} on the CPU, {g1:.5?} and {e1:.5?} on the card"
            )),
        }
    };
    same_measure(&mut card, &host, "at the start").map_err(named)?;
    cpu.iterate();
    card.iterate(&mut host).map_err(named)?;
    card.sync_to_cpu(&mut host).map_err(named)?;
    same_measure(&mut card, &host, "after a round").map_err(named)?;
    let ((r0, s0), (r1, s1)) = (cpu.arena_snapshot(), host.arena_snapshot());
    // float noise is a share of the numbers it is in
    let share = |a: &[f32], b: &[f32]| {
        let largest = a.iter().fold(0f32, |most, v| most.max(v.abs()));
        apart(a, b) / largest.max(1e-6)
    };
    let (regrets, sums) = (share(&r0, &r1), share(&s0, &s1));
    let free = apart(&learners(&cpu), &learners(&host));
    // (the short form of the exact table for pots of three adds up a thousand
    // products: what is left of them is rounded in the fifth digit)
    let exact = many == "three_way_table_v1" && cpu.cfg.positions.len() > 2;
    let close = if exact { 3e-4 } else { 3e-5 };
    if cpu.iteration != host.iteration || regrets > close || sums > 2e-6 || free > 1e-3 {
        return Err(named(format!(
            "one round: regrets {regrets:.1e} of the largest apart, sums {sums:.1e}, learners \
             {free:.1e}; round {} and {}",
            cpu.iteration, host.iteration
        )));
    }
    for _ in 0..3 {
        card.iterate(&mut host).map_err(named)?;
    }
    card.sync_to_cpu(&mut host).map_err(named)?;
    same_measure(&mut card, &host, "after four rounds").map_err(named)?;
    let side_game = match cpu.cfg.side_game {
        Some(SideGame::SevenDeuce { .. }) => "seven-deuce, ",
        Some(_) => "a side game, ",
        None => "",
    };
    Ok(format!(
        "{side_game}{}{} seats, {} spots, {many}, {plan}: one round {regrets:.1e} and {sums:.1e} \
         apart, measured {measured:.1e}; {done}",
        if calls { "calls off by seat, " } else { "" },
        cpu.cfg.positions.len(),
        cpu.nodes.len()
    ))
}

#[test]
#[ignore = "takes minutes; see the top of this file"]
fn random_preflop_games_match_the_cpu() {
    play_all(play);
}
