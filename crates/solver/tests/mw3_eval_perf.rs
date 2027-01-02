//! Three players after the flop on the processor: the ends of a hand against
//! brute force, and paired timings.
//!
//! For the timings build this test on both revisions and run the two programs in
//! turn: `cargo test --release -p solver --test mw3_eval_perf -- --ignored
//! --nocapture`. MW3_CASES names the spots, all of them without it. MW3_OUT is a
//! folder for the numbers each spot ends with, to compare the two revisions.

use std::{collections::HashSet, env, fs, sync::Arc, time::Instant};

use solver::{
    cards::{card_mask, parse_cards},
    icm::{bounty::Bounties, postflop::PostflopIcm},
    multiway::{
        eval::{compatible_mass, folded_cfv, terminal_cfv, terminal_cfv_brute},
        query::node_view,
        tree::{others, KIND_ACTION, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN},
        MwSolver, MwSpot, MwSpotConfig, MwTreeConfig, NP,
    },
    query::PathStep,
    store::Storage,
    tree::parse_sizes,
};

/// One raise and two calls before the flop.
const USUAL: [&str; NP] = [
    "22-99,A2s-A9s,K2s-KTs,Q5s-QTs,J7s-JTs,T7s-T9s,96s-98s,86s-87s,75s-76s,64s-65s,53s-54s,43s,\
     A2o-ATo,K8o-KTo,Q9o-QTo,J9o-JTo,T9o,98o",
    "22+,A2s+,K5s+,Q8s+,J8s+,T8s+,97s+,86s+,75s+,65s,54s,A8o+,KTo+,QTo+,JTo",
    "22-JJ,A2s-AJs,K9s-KQs,Q9s-QJs,J9s-JTs,T8s-T9s,97s-98s,86s-87s,75s-76s,65s,54s,AJo-AQo,KJo-KQo,\
     QJo",
];
const FEW: [&str; NP] = [
    "AA,KK,QQ,JJ,TT,99,AK,AQ,KQ,QJ,JT,T9s,98s,87s,A5s",
    "QQ-77,AQ,AJ,KQ,KJs,QJs,JTs,T9s,98s,A4s,A3s",
    "AA-88,AK,AQ,AJs,KQs,KJs,QJs,JTs,65s,54s",
];
const ANY: &str = "22+,A2+,K2+,Q2+,J2+,T2+,92+,82+,72+,62+,52+,42+,32";

fn config(
    board: &str,
    ranges: [&str; NP],
    pot: f64,
    stacks: [f64; NP],
    (bets, raises, max_raises): (&str, &str, u8),
) -> MwSpotConfig {
    let [bets, raises] = [bets, raises].map(|sizes| parse_sizes(sizes).unwrap());
    let mut tree = MwTreeConfig::uniform(pot, stacks[0], &bets, &raises);
    tree.stacks = stacks;
    tree.max_raises = max_raises;
    MwSpotConfig {
        board: board.into(),
        ranges: ranges.map(String::from),
        tree,
        seats: None,
    }
}

/// Five are left, or with `field` sixty, of whom 27 get a prize.
fn prizes(field: bool) -> PostflopIcm {
    let place = |k: usize| 30.0 / (k as f64 + 1.0);
    let (payouts, others, group) = if field {
        (
            (0..27).map(place).collect(),
            vec![15.0, 25.0, 33.0, 47.0, 60.0, 81.0],
            Some((30.0, 51)),
        )
    } else {
        let payouts = vec![40.0, 25.0, 15.0, 10.0, 10.0];
        (payouts, vec![15.0, 25.0], None)
    };
    let group = group.map(|(stack, count)| solver::preflop::FieldGroup { stack, count });
    PostflopIcm {
        before_hand: None,
        payouts,
        behind: None,
        others,
        field_groups: group.into_iter().collect(),
        bounties: None,
    }
}

fn knockout(mut icm: PostflopIcm) -> PostflopIcm {
    icm.bounties = Some(Bounties {
        seats: vec![9.0, 3.0, 6.0],
        elsewhere: 10.0,
        paid: 0.5,
        start: 0.0,
    });
    icm
}

/// From 0 to 1.
fn draw(seed: &mut u64) -> f32 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    (*seed >> 40) as f32 / (1u64 << 24) as f32
}

/// Every kind of end for every player, and the weight of the pairs the others
/// hold: on each street, with side pots, rake, prizes and bounties, on boards
/// where few hands tie, many do and all do, with a few hands and with any two
/// cards.
#[test]
fn ends_match_brute_force() {
    let short = [12.0, 30.0, 20.0];
    let menu = ("50 a", "a", 2);
    let one = "AA,KK,77,A9s,T8s,43s";
    let mut cases = vec![
        ("cash", config("Ks9d4c7h2s", FEW, 6.0, short, menu)),
        ("ties", config("9h9d8c8s2c", FEW, 6.0, short, menu)),
        ("board plays", config("AsKdQcJhTs", FEW, 6.0, short, menu)),
        ("prizes", config("Ks9d4c7h2s", FEW, 6.0, short, menu)),
        ("bounties", config("9h9d8c8s2c", FEW, 6.0, short, menu)),
        (
            "any two cards",
            config("Ks9d4c7h2s", [one, ANY, ANY], 6.0, short, ("a", "", 0)),
        ),
        ("turn", config("9h9d8c8s", FEW, 6.0, short, menu)),
        ("flop", config("Ks9d4c", FEW, 6.0, short, ("a", "a", 1))),
    ];
    cases[1].1.tree.rake_pct = 0.05;
    cases[1].1.tree.rake_cap = 3.0;
    cases[3].1.tree.icm = Some(prizes(false));
    cases[4].1.tree.icm = Some(knockout(prizes(true)));
    let mut seed = 19;
    for (name, config) in cases {
        let spot = MwSpot::new(config).unwrap();
        // the cards still to come
        let dealt = &parse_cards("7h2s").unwrap()[spot.board.len() - 3..];
        let blocked = dealt.iter().fold(0, |mask, &c| mask | card_mask(c));
        let mut seen = HashSet::new();
        let ends = spot.tree.nodes.iter().filter(|n| {
            matches!(n.kind, KIND_TERM_FOLD | KIND_TERM_SHOWDOWN)
                && seen.insert((n.kind, n.live, n.put.map(f32::to_bits)))
        });
        // the most any number is off, and as a share of the largest there could be
        let mut worst = [[0f64; 2]; 2];
        for (k, node) in ends.enumerate() {
            // most hands take another way, and some hardly ever come here
            let reach: [Vec<f32>; NP] = std::array::from_fn(|o| {
                let one = |mask: u64| match draw(&mut seed) {
                    x if x < 0.4 || mask & blocked != 0 => 0.0,
                    x if x < 0.5 => 1e-30 * x,
                    x => x,
                };
                spot.hands[o].iter().map(|h| h.mask).map(one).collect()
            });
            let reach = reach.each_ref().map(|reach| &reach[..]);
            for p in 0..NP {
                if name == "any two cards" && (p > 0 || k % 3 > 0) {
                    continue; // a billion pairs each
                }
                let (q, r) = others(p);
                let whole = |o: usize| reach[o].iter().map(|&w| w as f64).sum::<f64>();
                let want = terminal_cfv_brute(&spot, node, dealt, p, reach);
                let most = want.iter().fold(whole(q) * whole(r), |m, v| m.max(v.abs()));
                let [mut fast, mut exact, mut fast_mass, mut mass] =
                    [0; 4].map(|_| vec![0f32; want.len()]);
                terminal_cfv::<f32>(
                    &spot,
                    node,
                    dealt,
                    p,
                    reach,
                    &mut fast,
                    Some(&mut fast_mass),
                );
                terminal_cfv::<f64>(&spot, node, dealt, p, reach, &mut exact, None);
                compatible_mass(&spot, p, reach, &mut mass);
                let mut check = |got: &[f32], want: &dyn Fn(usize) -> f64, k: usize, much: f64| {
                    for (h, &x) in got.iter().enumerate() {
                        if spot.hands[p][h].mask & blocked != 0 {
                            continue;
                        }
                        let off = (x as f64 - want(h)).abs();
                        let share = off / most;
                        worst[k] = [worst[k][0].max(off), worst[k][1].max(share)];
                        assert!(
                            share <= much,
                            "{name} put {:?} live {:b} p {p}: {x} vs {}",
                            node.put,
                            node.live,
                            want(h)
                        );
                    }
                };
                check(&fast, &|h| want[h], 0, 1e-5);
                check(&exact, &|h| want[h], 1, 5e-7);
                let beside = |h: usize| {
                    let held = |o: usize| spot.hands[o].iter().zip(reach[o]);
                    let mine = spot.hands[p][h].mask;
                    let of_r = |mask: u64| {
                        let free = held(r).filter(|x| x.0.mask & mask == 0);
                        free.map(|x| *x.1 as f64).sum::<f64>()
                    };
                    let free = held(q).filter(|x| x.0.mask & mine == 0);
                    free.map(|(x, &w)| w as f64 * of_r(mine | x.mask))
                        .sum::<f64>()
                };
                let pairs: Vec<f64> = (0..want.len()).map(beside).collect();
                check(&fast_mass, &|h| pairs[h], 0, 1e-5);
                check(&mass, &|h| pairs[h], 1, 5e-7);
                if node.live & 1 << p == 0 && spot.icm.is_none() {
                    folded_cfv::<f32>(&spot, node, p, reach, &mut fast);
                    check(&fast, &|h| want[h], 0, 1e-5);
                }
            }
        }
        println!(
            "{name}: {} kinds of end; in single precision at most {:.1e} off, a share of {:.1e}; \
             in double {:.1e}, {:.1e}",
            seen.len(),
            worst[0][0],
            worst[0][1],
            worst[1][0],
            worst[1][1]
        );
    }
}

/// A spot by name, and how many rounds to time (0: how fast it opens, no more).
fn case(name: &str) -> (MwSpotConfig, u32) {
    let (even, short) = ([100.0; NP], [12.0, 30.0, 20.0]);
    let few_sizes = ("66", "a", 2);
    let (river, turn) = ("Ks9d4c7h2s", "Ks9d4c7h");
    let with = |mut config: MwSpotConfig, icm| {
        config.tree.icm = Some(icm);
        config
    };
    let deep = [975.0; NP];
    match name {
        "river" => (
            config("Ks7h2d5c4h", USUAL, 80.0, deep, ("50 100", "100", 3)),
            800,
        ),
        "river-few" => (config(river, FEW, 30.0, even, ("50 100", "100", 2)), 3000),
        "river-any" => (
            config(river, [ANY; NP], 80.0, [400.0; NP], ("66", "100", 2)),
            500,
        ),
        "river-side" => {
            let stacks = [20.0, 120.0, 60.0];
            (config(river, USUAL, 30.0, stacks, ("50 a", "a", 2)), 1500)
        }
        "river-icm" => {
            let config = config(river, USUAL, 6.0, [40.0; NP], ("50", "100", 2));
            (with(config, prizes(false)), 1000)
        }
        "river-pko" => {
            let config = config(river, USUAL, 6.0, short, ("50", "a", 2));
            (with(config, knockout(prizes(true))), 1500)
        }
        "turn" => (config("Ks7h2d5c", USUAL, 80.0, deep, ("66", "100", 2)), 10),
        "turn-side" => {
            let stacks = [20.0, 120.0, 60.0];
            (config(turn, USUAL, 30.0, stacks, few_sizes), 50)
        }
        "turn-icm" => {
            let config = config(turn, USUAL, 6.0, short, few_sizes);
            (with(config, prizes(false)), 25)
        }
        "flop" => (config("Ks7h2d", FEW, 80.0, [160.0; NP], ("66", "", 1)), 3),
        "flop-icm" => {
            let config = config("Ks9d4c", FEW, 6.0, short, ("33 75", "60", 2));
            (with(config, prizes(true)), 0)
        }
        _ => panic!("no spot {name}"),
    }
}

/// The numbers of Browse at the start and after each first action.
fn browse(s: &MwSolver) -> Vec<f64> {
    let first = 0..s.spot.tree.nodes[0].num_children as usize;
    let first = first.map(|index| vec![PathStep::Action { index }]);
    let views = std::iter::once(vec![])
        .chain(first)
        .filter_map(|path| node_view(s, &path).ok());
    let hands = views.flat_map(|view| view.players.into_iter().flat_map(|p| p.hands));
    hands
        .flat_map(|h| [h.ev, h.eq].map(|x| x.map_or(-1.0, f64::from)))
        .collect()
}

/// What `work` gives, and the seconds it takes: done over and over for a fifth
/// of a second.
fn timed<T>(mut work: impl FnMut() -> T) -> (T, f64) {
    let (start, mut times) = (Instant::now(), 0);
    loop {
        let got = work();
        times += 1;
        let gone = start.elapsed().as_secs_f64();
        if gone > 0.2 {
            return (got, gone / times as f64);
        }
    }
}

#[test]
#[ignore = "timings, for two revisions in turn"]
fn solve_check_and_browse() {
    let all = "river,river-few,river-any,river-side,river-icm,river-pko,turn,turn-side,turn-icm,\
               flop,flop-icm";
    let names = env::var("MW3_CASES").unwrap_or(all.into());
    for name in names.split(',') {
        let (config, rounds) = case(name);
        let (spot, open) = timed(|| Arc::new(MwSpot::new(config.clone()).unwrap()));
        let nodes = spot.tree.nodes.len();
        if rounds == 0 {
            let said = serde_json::json!({"case": name, "nodes": nodes, "open": open});
            println!("MW3 {said}");
            continue;
        }
        let mut s = MwSolver::new(spot.clone(), Storage::F32);
        // the first round touches all memory for the first time
        s.iterate();
        let start = Instant::now();
        (0..rounds).for_each(|_| s.iterate());
        let solve = start.elapsed().as_secs_f64();
        let (end, check) = timed(|| s.progress(0.0));
        let (seen, browse) = timed(|| browse(&s));
        let said = serde_json::json!({
            "case": name, "nodes": nodes, "rounds": rounds,
            "open": open, "solve": solve, "check": check, "browse": browse,
            "exploit_pct": end.exploit_pct_pot, "evs": end.evs,
        });
        println!("MW3 {said}");
        let Ok(folder) = env::var("MW3_OUT") else {
            continue;
        };
        // EVs, how far from optimal, Browse, then how often each hand does what,
        // at up to a thousand nodes
        let mut numbers = [&end.evs[..], &[end.exploit_pct_pot], &seen].concat();
        let ids = 0..nodes as u32;
        let acts: Vec<u32> = ids
            .filter(|&id| spot.tree.nodes[id as usize].kind == KIND_ACTION)
            .collect();
        for &id in acts.iter().step_by(acts.len().div_ceil(1000)) {
            numbers.extend(s.average_strategy(id).iter().map(|&x| x as f64));
        }
        let bytes: Vec<u8> = numbers.iter().flat_map(|x| x.to_le_bytes()).collect();
        fs::write(format!("{folder}/{name}.f64"), bytes).unwrap();
    }
}
