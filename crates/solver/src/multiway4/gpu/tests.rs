use super::*;
use crate::{
    cards::{combo_from_index, combo_to_string, parse_cards, rank},
    icm::{bounty::Bounties, postflop::PostflopIcm},
    multiway4::{eval, tree::Kind, Mw4SpotConfig, Mw4TreeConfig},
    parse_sizes,
    query::HandEdit,
    LockMode, PathStep, Range as HandRange,
};
use std::sync::atomic::{AtomicUsize, Ordering};

const RANGES: [&str; 4] = [
    "AA,JsJc,Td9d,7h6h,8s8c,5c5d:0.23",
    "AdAc,QJs,JsJc,7c6c,JhTd,8h8s,3h4h",
    "7h6h,7d6d,AsAc,3c4c,Ts9s,JsJc,8c8d,QdJh",
    "4s3s,5d5s,JsJc,AdAh,7s6s,AhQd,8h8d,Th9c",
];
const SYMMETRIC: [&str; 4] = ["AA,76s", "QQ,JTs", "JJ,87s", "TT,65s"];

fn config(board: &str, ranges: [&str; 4], bets: &str) -> Mw4SpotConfig {
    Mw4SpotConfig::new(
        board,
        ranges,
        Mw4TreeConfig::uniform(20., 10., &parse_sizes(bets).unwrap(), &[]),
    )
}

pub(super) fn prizes(pko: bool) -> PostflopIcm {
    PostflopIcm {
        before_hand: None,
        payouts: vec![90., 50., 32., 18., 12.],
        others: vec![20., 8.],
        behind: None,
        field_groups: vec![],
        bounties: pko.then_some(Bounties {
            start: 5.,
            seats: vec![7., 23., 12.5, 15.],
            elsewhere: 22.,
            paid: 0.5,
        }),
    }
}

fn cpu(cfg: Mw4SpotConfig, storage: Storage, algo: Algorithm) -> Mw4Solver {
    let spot = Arc::new(Mw4Spot::new_with_limit(cfg, Some(12_000_000)).unwrap());
    let mut s = Mw4Solver::new(spot, storage);
    s.algo = algo;
    s
}

fn bytes(s: &mut Mw4Solver) -> Vec<u8> {
    let mut b = Vec::new();
    s.save(&mut b).unwrap();
    b
}

#[test]
fn allocation_plan_matches_ordered_runouts_without_cuda() {
    for board in ["Ks9s4s", "Ks9s4s2s", "Ks9s4s2s8d"] {
        for storage in [Storage::F32, Storage::Compressed] {
            let mut s = cpu(config(board, SYMMETRIC, "a"), storage, Algorithm::Dcfr);
            for iso in [true, false] {
                s.set_use_isomorphism(iso).unwrap();
                let layout = Layout::of(&s, s.algo);
                let mut total = 0;
                let base = s.spot.hands.each_ref().map(|hs| {
                    let b = total;
                    total += hs.len() as u32;
                    b
                });
                let plan = Plan::new(&s, &layout, base, total).unwrap();
                assert_eq!(plan.nodes.len() as u64, layout.counts.nodes);
                assert!(layout.bytes > s.arena_bytes());
                assert!(
                    solver_gpu_bytes(&s, Algorithm::PcfrPlus) >= layout.bytes + s.arena_bytes() / 2
                );
                if iso {
                    assert_eq!(layout.bytes, gpu_bytes(s.spot(), s.storage, s.algo));
                }
                assert_eq!(check_budget(layout.bytes, layout.bytes), Ok(()));
                let cap = layout.bytes - 1;
                let message = Mw4GpuSolver::with_budget(&s, s.algo, cap).err().unwrap();
                assert!(message.contains("GPU memory"));
                assert!(message.contains(&format!("{} bytes", layout.bytes)));
                assert!(message.contains(&format!("{cap} bytes")));
            }
        }
    }
}

#[test]
fn sorted_hands_cannot_alias_the_next_device_table() {
    for (board, width, icm, needed) in [
        ("Ks9d4c2h", 32, false, false),
        ("Ks9d4c2h", 33, false, true),
        ("Ks9d4c2h8d", 79, false, false),
        ("Ks9d4c2h8d", 80, false, true),
        ("Ks9d4c2h8d", 64, true, false),
        ("Ks9d4c2h8d", 65, true, true),
        ("Ks9d4c2h8d", 128, true, true),
        ("Ks9d4c2h8d", 129, true, true),
    ] {
        let mut cfg = sample_config(board, width, "");
        if icm {
            cfg.tree.icm = Some(prizes(true));
        }
        let s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
        let mut layout = Layout::of(&s, s.algo);
        let base = std::array::from_fn(|p| (p * width) as u32);
        let mut plan = Plan::new(&s, &layout, base, (width * NP) as u32).unwrap();
        plan.check_order(&layout, needed).unwrap();
        Plan::check_partials(&layout, s.spot()).unwrap();
        assert_eq!(
            layout.at.regrets - layout.at.partials,
            if icm && width > 64 {
                u64::from(PIVOTS) * width as u64 * 12
            } else {
                0
            }
        );
        layout.at.partials += 8;
        assert!(Plan::check_partials(&layout, s.spot()).is_err());
        layout.at.partials -= 8;
        assert!(plan.check_order(&layout, !needed).is_err());
        if !needed {
            continue;
        }
        for (b, run) in s.spot.boards.iter().enumerate() {
            for (p, hands) in run.hands.iter().enumerate() {
                let at = (b * NP + p) * width;
                let row = &plan.order[at..at + width];
                assert!(row
                    .iter()
                    .take(hands.len())
                    .copied()
                    .eq(hands.iter().map(|h| h.index)));
                assert!(row[hands.len()..].iter().all(|&i| i == u16::MAX));
            }
        }
        let next = layout.at.mirrors;
        layout.at.mirrors = layout.at.order;
        assert!(plan.check_order(&layout, true).is_err());
        layout.at.mirrors = next;
        plan.order.pop();
        assert!(plan.check_order(&layout, true).is_err());
    }
}

// Probe a terminal with arbitrary nonuniform reaches, before any down sweep.
// Only the test instance's first node and first work-list entry are replaced.
fn probe(g: &mut Mw4GpuSolver, id: usize, p: usize, reach: eval::Reach<'_>) -> Vec<f64> {
    probe_mode(g, id, p, reach, 2)
}

fn probe_mode(
    g: &mut Mw4GpuSolver,
    id: usize,
    p: usize,
    reach: eval::Reach<'_>,
    mode: u32,
) -> Vec<f64> {
    let c = g.params;
    let mut n = g.nodes[id];
    n.reach = c.base;
    g.mem.put(c.at.nodes, &[n]).unwrap();
    g.mem.put(c.at.work, &[0u32]).unwrap();
    let step = Step {
        p: p as u32,
        mode,
        ..Step::default()
    };
    let kind = plan::work_list(&n, share_pairs(&g.spot));
    // The test oracle accepts f64 reaches, even 1e-202 and the smallest
    // f64. Such inputs don't fit the spot's f32 format. Decompose just
    // those extremes by exponent. Each component is still priced on the
    // card; trilinearity lets us restore its units in the test harness.
    // Keep mixtures of 1 and 1e-22 together to test cancellation on device.
    let planes = reach.map(|row| {
        let mut rest = row.to_vec();
        let mut parts = Vec::new();
        loop {
            let k = reach_factor(&rest);
            let mut plane = Vec::with_capacity(row.len());
            for v in &mut rest {
                if (*v * k) as f32 > 0. {
                    plane.push((*v * k) as f32);
                    *v = 0.;
                } else {
                    plane.push(0.);
                }
            }
            parts.push((k, plane));
            if rest.iter().all(|&v| v == 0.) {
                break;
            }
        }
        parts
    });
    let mut result = vec![0.; c.nh[p] as usize];
    let mut values = vec![0f32; result.len()];
    let mut all = vec![0f32; c.total as usize];
    let [x, y, z] = [(p + 1) % NP, (p + 2) % NP, (p + 3) % NP];
    for a in &planes[x] {
        for b in &planes[y] {
            for d in &planes[z] {
                for (q, (_, row)) in [(x, a), (y, b), (z, d)] {
                    let at = c.base[q] as usize;
                    all[at..at + row.len()].copy_from_slice(row);
                }
                g.mem.put(c.at.reaches, &all).unwrap();
                g.terminal(step, 0, 1, c.nh[p], kind).unwrap();
                g.mem.get(c.at.values, &mut values).unwrap();
                g.synchronize().unwrap();
                let unit = if n.kind < plan::CHANCE {
                    1.
                } else {
                    g.chip_unit
                };
                for (total, &v) in result.iter_mut().zip(&values) {
                    assert!(v.is_finite());
                    *total += f64::from(v) * (unit / a.0) / b.0 / d.0;
                }
            }
        }
    }
    result
}

fn compare_leaves(mut s: Mw4Solver) {
    // The test reaches can deliberately break suit symmetry.
    s.set_use_isomorphism(false).unwrap();
    let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
    let spot = s.spot();
    let mut max = 0f64;
    let mut seen = [false; 16];
    let mut count = 0;
    for id in 0..g.nodes.len() {
        let (idx, board) = g.origins[id];
        let n = &spot.tree.nodes[idx];
        if !matches!(n.kind, Kind::Fold | Kind::Showdown) {
            continue;
        }
        seen[n.live as usize] = true;
        let reach: [Vec<_>; NP] = std::array::from_fn(|p| {
            spot.weights[p]
                .iter()
                .enumerate()
                .map(|(i, w)| w * ((i * 17 + p * 7 + id * 11) % 23) as f64 / 23.)
                .collect()
        });
        let w = reach.each_ref().map(Vec::as_slice);
        for p in 0..NP {
            let mut expected = vec![0.; w[p].len()];
            eval::terminal_cfv(spot, idx, board, p, w, &mut expected).unwrap();
            let got = probe(&mut g, id, p, w);
            let mass = eval::compatible_mass(spot, board, p, w).unwrap();
            for (i, (a, b)) in expected.iter().zip(got).enumerate() {
                let err = (a - b).abs();
                assert!(
                    err <= 5e-5 * mass[i],
                    "{idx} {board} seat {p} hand {i}: {a} vs {b}"
                );
                max = max.max(err);
                count += 1;
            }
        }
    }
    assert!(seen[1..].iter().all(|v| *v));
    if spot.config.tree.rake_pct > 0. {
        // Two pots in a row with different players to win them: the second
        // must not reuse the first one's winning mass, on both cash kernels.
        assert!(spot.payoffs.tables.iter().flatten().any(|t| {
            t.pots.windows(2).any(|pots| {
                pots[0].eligible != pots[1].eligible && pots[1].eligible.count_ones() >= 2
            })
        }));
    }
    eprintln!(
        "{} CFVs, max abs {max:e}, {} hands",
        count,
        spot.hands[0].len()
    );
}

#[test]
fn terminal_cfvs_cash_rake_dead_cards_icm_pko_side_pots() {
    for mode in 0..5 {
        let mut cfg = config("Ks9d4c2h8d", RANGES, "50 a");
        cfg.dead = "As6d".into();
        if mode > 0 {
            cfg.tree.stacks = [4.25, 8.5, 12., 17.];
        }
        if mode == 1 {
            cfg.tree.rake_pct = 0.08;
            cfg.tree.rake_cap = 2.75;
        }
        if mode >= 2 {
            cfg.tree.icm = Some(prizes(mode >= 3));
        }
        if mode == 4 {
            // Shuffle the all-ins. A seat's position does not encode which
            // side pots it can win, even with equal starting contributions.
            cfg.tree.stacks = [15., 3., 12., 6.];
        }
        compare_leaves(cpu(cfg, Storage::F32, Algorithm::Dcfr));
    }
    for pko in [false, true] {
        let mut cfg = config("Ks9d4c2h8d", ["TT+,AKs,AQs,KQs,76s,65s"; 4], "a");
        cfg.tree.stacks = [3., 6., 9., 9.];
        if pko {
            cfg.tree.icm = Some(prizes(true));
        } else {
            cfg.tree.rake_pct = 0.05;
        }
        compare_leaves(cpu(cfg, Storage::Compressed, Algorithm::PcfrPlus));
    }
}

pub(super) fn diff(a: &Mw4Progress, b: &Mw4Progress) -> (f64, f64, f64) {
    assert_eq!(a.iteration, b.iteration);
    for report in [a, b] {
        assert!(report.evs.iter().chain(&report.gaps).all(|x| x.is_finite()));
        assert!(report.exploit_pct_pot.is_finite());
    }
    let d = |x: [f64; 4], y: [f64; 4]| {
        x.iter()
            .zip(y)
            .map(|(v, w)| (v - w).abs())
            .fold(0., f64::max)
    };
    (
        d(a.evs, b.evs),
        d(a.gaps, b.gaps),
        (a.exploit_pct_pot - b.exploit_pct_pot).abs(),
    )
}

fn strategy_diff(a: &Mw4Solver, b: &Mw4Solver) -> f64 {
    strategy_errors(a, b).max
}

// Differences at a nearly unreachable information set can be arbitrarily
// large even with matching EV and BR. Report that maximum and its support.
// The gates cover every probability (including off-path decisions), root
// play, mean absolute error, and the separately evaluated economic result.
fn check_play(a: &Mw4Solver, b: &Mw4Solver, root: f64, mean: f64) -> f64 {
    let errors = strategy_errors(a, b);
    let avg = errors.mean();
    eprintln!(
        "MW4_PLAY max={} root={} mean={avg} n={} simplex={} peak={}",
        errors.max,
        errors.root,
        errors.count,
        errors.simplex,
        worst_hand(a, b, &errors)
    );
    assert!(errors.root < root && avg < mean, "{errors:?}");
    errors.max
}

#[derive(Default, Debug)]
pub(super) struct StrategyErrors {
    pub max: f64,
    pub root: f64,
    pub sum: f64,
    pub count: usize,
    pub simplex: f64,
    pub location: [usize; 3],
}

impl StrategyErrors {
    pub fn mean(&self) -> f64 {
        self.sum / self.count.max(1) as f64
    }
}

pub(super) fn strategy_errors(a: &Mw4Solver, b: &Mw4Solver) -> StrategyErrors {
    let mut errors = StrategyErrors::default();
    for (idx, node) in a.spot.tree.nodes.iter().enumerate() {
        let Kind::Action(p) = node.kind else {
            continue;
        };
        let nh = a.spot.hands[p].len();
        for (i, board) in a.spot.boards.iter().enumerate() {
            if node.street as usize + 3 != a.spot.board.len() + board.dealt.len() {
                continue;
            }
            let x = a.average(idx, i);
            let y = b.average(idx, i);
            assert_eq!(x.len(), y.len());
            for sigma in [&x, &y] {
                for hand in 0..nh {
                    let total: f64 = sigma
                        .iter()
                        .skip(hand)
                        .step_by(nh)
                        .map(|&v| {
                            assert!(v.is_finite() && (0.0..=1.000001).contains(&v));
                            f64::from(v)
                        })
                        .sum();
                    errors.simplex = errors.simplex.max((total - 1.).abs());
                    assert!(
                        (total - 1.).abs() < 2e-6,
                        "node {idx} board {i} hand {hand}: {total}"
                    );
                }
            }
            for (j, (&u, &v)) in x.iter().zip(y.iter()).enumerate() {
                let d = (f64::from(u) - f64::from(v)).abs();
                if errors.max < d {
                    errors.max = d;
                    errors.location = [idx, i, j];
                }
                if idx == 0 {
                    errors.root = errors.root.max(d);
                }
                errors.count += 1;
                errors.sum += d;
            }
        }
    }
    errors
}

pub(super) fn path_to(spot: &Mw4Spot, idx: usize, board: usize) -> Vec<PathStep> {
    use crate::cards::card_to_string;
    let mut path = Vec::new();
    let mut node = idx;
    let mut runout = spot.boards[board].dealt.iter().rev();
    while node != 0 {
        let (prev, step) = spot
            .tree
            .nodes
            .iter()
            .enumerate()
            .find_map(|(id, n)| match n.kind {
                Kind::Chance(child) if child == node => Some((
                    id,
                    PathStep::Card {
                        card: card_to_string(*runout.next().unwrap()),
                    },
                )),
                Kind::Action(_) => n
                    .actions
                    .iter()
                    .position(|&(_, k)| k == node)
                    .map(|index| (id, PathStep::Action { index })),
                _ => None,
            })
            .unwrap();
        path.push(step);
        node = prev;
    }
    path.reverse();
    path
}

// Locate the largest unweighted frequency discrepancy without dropping
// blocked, locked or unreached decisions. Also report the probability
// mass carried by this exact hand and betting line on this board.
pub(super) fn worst_hand(
    a: &Mw4Solver,
    b: &Mw4Solver,
    errors: &StrategyErrors,
) -> serde_json::Value {
    let [idx, board, j] = errors.location;
    let spot = a.spot();
    let Kind::Action(p) = spot.tree.nodes[idx].kind else {
        return serde_json::Value::Null;
    };
    let nh = spot.hands[p].len();
    let h = j % nh;
    let path = path_to(spot, idx, board);
    let info = |s: &Mw4Solver| {
        let reach = s.reach_at(&path).unwrap();
        let mass = s.compatible_mass(&path, p).unwrap();
        let all = reach[p].iter().zip(&mass).map(|(x, y)| x * y).sum::<f64>();
        let weight = reach[p][h] * mass[h];
        serde_json::json!({"freq":s.average(idx,board)[j],"line":all/spot.root_mass(),"hand_line":weight/spot.root_mass()})
    };
    serde_json::json!({"node":idx,"board":board,"seat":p,"hand":h,"action":j/nh,"path":path, "cpu":info(a),"gpu":info(b)})
}

fn paired(mut s: Mw4Solver, rounds: usize) {
    let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
    assert_eq!(g.device_bytes(), solver_gpu_bytes(&s, s.algo));
    let before = s.progress();
    let start = g.progress().unwrap();
    let (x, y, z) = diff(&before, &start);
    assert!(x.max(y).max(z) < 2e-5, "initial {before:?} {start:?}");
    for _ in 0..rounds {
        assert!(s.iterate());
        assert!(g.iterate().unwrap());
    }
    let mut other = g.to_cpu().unwrap();
    let a = s.progress();
    let b = g.progress().unwrap();
    let (ev, br, pct) = diff(&a, &b);
    let play = check_play(&s, &other, 1e-3, 1e-4);
    let (x, y, z) = diff(&other.progress(), &b);
    eprintln!("{} {:?} {:?} iso={} rounds={rounds} EV={ev:e} BR={br:e} pct={pct:e} strategy={play:e} download={x:e}/{y:e}/{z:e}",
        s.spot.config.board,s.algo,s.storage,s.uses_isomorphism());
    assert_eq!(a.iteration, b.iteration);
    assert!(x.max(y).max(z) < 2e-5);
    assert!(ev.max(br).max(pct) < 1e-4 && play < 0.05);
    let file = bytes(&mut other);
    assert_eq!(&file[..8], b"GTO4PF01");
    let mut loaded = Mw4Solver::load(&file[..], 12_000_000, 1 << 30).unwrap();
    assert!(bytes(&mut loaded) == file);
    let mut resumed = Mw4GpuSolver::from_solver(&loaded).unwrap();
    loaded.iterate();
    resumed.iterate().unwrap();
    g.iterate().unwrap();
    let mut synced = resumed.to_cpu().unwrap();
    assert!(bytes(&mut synced) == bytes(&mut g.to_cpu().unwrap()));
    assert!(check_play(&loaded, &synced, 1e-3, 1e-4) < 0.05);
}

#[test]
fn river_dcfr_and_compressed_pko() {
    paired(
        cpu(
            config("Ks9d4c2h8d", RANGES, "50"),
            Storage::F32,
            Algorithm::Dcfr,
        ),
        12,
    );
    let mut cfg = config("Ks9d4c2h8d", RANGES, "a");
    cfg.tree.stacks = [3., 6., 9., 9.];
    cfg.tree.icm = Some(prizes(true));
    paired(cpu(cfg, Storage::Compressed, Algorithm::PcfrPlus), 6);
}

#[test]
fn turn_suit_twins_and_locks() {
    let make = || {
        cpu(
            config("Ks9s4s2s", SYMMETRIC, "a"),
            Storage::Compressed,
            Algorithm::PcfrPlus,
        )
    };
    paired(make(), 4);
    let mut s = make();
    s.iterate();
    s.lock_node(
        &[],
        LockMode::Range {
            freqs: vec![1., 3.],
        },
    )
    .unwrap();
    let mut path = vec![PathStep::Action { index: 0 }; 4];
    path.push(PathStep::Card { card: "6h".into() });
    s.lock_node(
        &path,
        LockMode::Hands {
            edits: vec![HandEdit {
                combo: "7c6c".into(),
                freqs: vec![0., 1.],
            }],
        },
    )
    .unwrap();
    s.lock_node(&path[..1], LockMode::Freeze).unwrap();
    paired(s, 3);
}

#[test]
fn short_flop_and_mid_round_stop() {
    let mut s = cpu(
        config("Ks9s4s", SYMMETRIC, "a"),
        Storage::F32,
        Algorithm::Dcfr,
    );
    let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
    let start = bytes(&mut s);
    // Count polls in one complete round so cancellation happens after
    // actual stores were updated, regardless of the launch batch sizes.
    let polls = AtomicUsize::new(0);
    assert!(g
        .iterate_until(&|| {
            polls.fetch_add(1, Ordering::Relaxed);
            false
        })
        .unwrap());
    let half = polls.load(Ordering::Relaxed) / 2;
    let completed = bytes(&mut g.to_cpu().unwrap());
    assert!(completed != start);
    let calls = AtomicUsize::new(0);
    assert!(!g
        .iterate_until(&|| calls.fetch_add(1, Ordering::Relaxed) >= half)
        .unwrap());
    assert_eq!(g.iteration(), 1);
    let mut partial = g.to_cpu().unwrap();
    assert!(bytes(&mut partial) != completed);
    // A resumed sweep from that partial state must agree on both engines.
    partial.iterate();
    g.iterate().unwrap();
    assert!(strategy_diff(&partial, &g.to_cpu().unwrap()) < 1e-4);
    drop(g);
    let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
    let calls = AtomicUsize::new(0);
    assert!(!g
        .iterate_until(&|| calls.fetch_add(1, Ordering::Relaxed) >= half)
        .unwrap());
    assert!(bytes(&mut g.to_cpu().unwrap()) == start);
    assert_eq!(g.iteration(), 0);
    let calls = AtomicUsize::new(0);
    assert!(g
        .progress_until(&|| calls.fetch_add(1, Ordering::Relaxed) >= half / 2)
        .unwrap()
        .is_none());
    drop(g);
    paired(s, 3);
}

fn follow(g: &Mw4GpuSolver, path: &[usize]) -> (usize, usize) {
    let idx = path
        .iter()
        .fold(0, |idx, &a| g.spot.tree.nodes[idx].actions[a].1);
    let id = g.origins.iter().position(|&pair| pair == (idx, 0)).unwrap();
    (idx, id)
}

#[test]
fn ordered_pko_all_75_rank_orders() {
    // All four kickers are available independently, including a four-way tie.
    let mut cfg = config(
        "2c2d2h2s3c",
        [
            "Ac4c,Kc4c,Qc4c,Jc4c",
            "Ad4d,Kd4d,Qd4d,Jd4d",
            "Ah4h,Kh4h,Qh4h,Jh4h",
            "As4s,Ks4s,Qs4s,Js4s",
        ],
        "a",
    );
    cfg.tree.stacks = [3., 6., 9., 9.];
    cfg.tree.icm = Some(prizes(true));
    let s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
    let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
    let (idx, id) = follow(&g, &[0, 0, 1, 1, 1, 1]);
    assert_eq!(g.nodes[id].kind, plan::ORDERED);
    let mut count = 0;
    for code in 0..=u8::MAX {
        let rank: [u8; NP] = std::array::from_fn(|i| (code >> (2 * i)) & 3);
        if (0..*rank.iter().max().unwrap()).any(|x| !rank.contains(&x)) {
            continue;
        }
        count += 1;
        let mut reach = [[0.; 4]; 4];
        for i in 0..NP {
            reach[i][rank[i] as usize] = 1.;
        }
        let w = reach.each_ref().map(|r| &r[..]);
        for p in 0..NP {
            let mut expected = [0.; 4];
            eval::terminal_cfv(s.spot(), idx, 0, p, w, &mut expected).unwrap();
            let got = probe(&mut g, id, p, w);
            for (u, v) in expected.iter().zip(got) {
                assert!((u - v).abs() < 3e-6, "{rank:?} seat {p}: {u} vs {v}");
            }
        }
    }
    assert_eq!(count, 75);
}

#[test]
fn conditional_values_keep_rare_compatible_deals() {
    // A total CFV comparison on its own would accept throwing out this
    // entire tail. Compare prices conditional on a compatible deal.
    // The broad first seat forces the general pair sweep. The small
    // version takes the subset path, where there is no subtraction.
    for (pko, first) in [
        (true, "QcQd:0.73"),
        (false, "QcQd:0.73"),
        (true, "66+,ATs+,KQ"),
        (false, "66+,ATs+,KQ"),
        (true, "44+,AT+,KQ,JT,98s"),
        (false, "44+,AT+,KQ,JT,98s"),
    ] {
        let mut cfg = config(
            "2c2d2h2s3c",
            [first, "KcKd:0.47", "Ah8c", "8c4d,5s6s:1e-22"],
            "a",
        );
        cfg.tree.stacks = [3., 6., 9., 9.];
        if pko {
            cfg.tree.icm = Some(prizes(true));
        }
        let s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
        let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
        let (idx, id) = follow(&g, &[0, 0, 1, 1, 1, 1]);
        for factor in [1., 1e-13, 1e-180] {
            let mut w = s.spot.reach();
            let tail: Vec<_> = w[3]
                .iter()
                .map(|&v| if v < 1. { v * factor } else { v })
                .collect();
            w[3] = &tail;
            for p in 0..NP {
                let mass = eval::compatible_mass(s.spot(), 0, p, w).unwrap();
                let mut expected = vec![0.; w[p].len()];
                eval::terminal_cfv(s.spot(), idx, 0, p, w, &mut expected).unwrap();
                let got = probe(&mut g, id, p, w);
                for i in 0..expected.len() {
                    if mass[i] > 0. {
                        assert!(
                            (got[i] / mass[i] - expected[i] / mass[i]).abs() < 3e-5,
                            "pko={pko} seat {p} hand {i}, {} vs {} at mass {}",
                            got[i],
                            expected[i],
                            mass[i]
                        );
                    } else {
                        assert_eq!(got[i], 0.);
                    }
                }
            }
        }
    }
    let mut cfg = config("2c4d7h9sJc", ["AA:1e-45", "KsKh", "QcQd", "TcTd"], "");
    cfg.tree.sizing[0][2].bet = parse_sizes("a").unwrap();
    paired(cpu(cfg, Storage::F32, Algorithm::Dcfr), 3);
}

#[test]
fn rounding_an_uncalled_bet_cannot_break_an_exact_tie() {
    // Quads always win. With check/fold opponents the two root actions
    // are worth 20. At these weights (30 * mass - 10 * mass) and
    // 20 * mass round differently. A false positive regret would turn
    // a uniform strategy into a pure bet. Keep a real small edge too.
    for call in [0., 1. / 1_048_576., 1. / 32_768.] {
        let hands = ["AsAh", "KsKh:0.2", "QsQh:0.2", "JsJh:0.24"];
        let mut s = cpu(
            config("AcAd6h4c2h", hands, "a"),
            Storage::F32,
            Algorithm::Dcfr,
        );
        for root in 0..2 {
            let mut path = vec![PathStep::Action { index: root }];
            for (p, hand) in ["KsKh", "QsQh", "JsJh"].into_iter().enumerate() {
                let f = if root == 1 && p == 0 { call } else { 0. };
                s.lock_node(
                    &path,
                    LockMode::Hands {
                        edits: vec![HandEdit {
                            combo: hand.into(),
                            freqs: vec![1. - f, f],
                        }],
                    },
                )
                .unwrap();
                path.push(PathStep::Action { index: 0 });
            }
        }
        let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
        for _ in 0..3 {
            assert!(s.iterate());
            assert!(g.iterate().unwrap());
        }
        let other = g.to_cpu().unwrap();
        let a = s.average(0, 0);
        let b = other.average(0, 0);
        if call == 0. {
            assert_eq!(a[1], 0.5);
        } else {
            assert!(a[1] > 0.9);
        }
        assert!(
            (a[1] - b[1]).abs() < 1e-6,
            "call={call}, CPU={}, GPU={}",
            a[1],
            b[1]
        );
    }
}

#[test]
fn a_blocked_main_hand_still_learns_from_a_tiny_root_prior() {
    // Use real input weights and the complete solver here. The terminal
    // probe's binary64 exponent planes cannot rescue an erased prior.
    for tournament in [false, true] {
        let mut cfg = config(
            "Ks9d4c2h8d",
            ["AcAh,6h6s", "KcKd,QcQd", "Ad7c", "7c6d,7h6h:1e-35"],
            "a",
        );
        if tournament {
            cfg.tree.icm = Some(prizes(true));
        }
        let s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
        assert!(s.spot.root_mass() > 0. && s.spot.root_mass() < 1e-30);
        paired(s, 3);
    }
}

#[test]
fn an_unrepresentable_reciprocal_refuses_upload_without_losing_the_cpu_game() {
    // At most one opponent can hold the ace. Every legal deal therefore
    // needs at least two 1e-35 tails, even after lifting the ranges.
    let cfg = config(
        "5c6d7h8s9c",
        [
            "QcQd",
            "AcKs,2c2d:1e-35",
            "AcJs,3c3d:1e-35",
            "AcTs,4c4d:1e-35",
        ],
        "a",
    );
    let mut s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
    assert!(s.spot.root_mass() > 0. && s.spot.root_mass() < 1e-60);
    assert!(s.iterate());
    let before = bytes(&mut s);
    let Err(reason) = Mw4GpuSolver::from_solver(&s) else {
        panic!("lost a positive reach on upload");
    };
    assert!(reason.contains("compatible weights"), "{reason}");
    assert_eq!(before, bytes(&mut s));
    assert!(s.progress().exploit_pct_pot.is_finite());
}

#[test]
fn direct_board_chop_and_more_hands_than_threads() {
    let cfg = config(
        "AsKsQsJsTs",
        ["22+,AT+,A9s-A2s,KQ,KJ,KT,K9s-K5s,QJ,QT,Q9s-Q7s,JT,J9s,J8s,T9s-54s"; 4],
        "",
    );
    let s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
    assert!(s.spot.hands[0].len() > 128);
    let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
    let p = g.progress().unwrap();
    assert_eq!(p.evs, [0.; 4]);
    assert_eq!(p.gaps, [0.; 4]);
    assert_eq!(s.progress().evs, p.evs);
    let mut cfg = config(
        "Ks9d4c2h8d",
        [
            "22+,AT+,A9s-A2s,KQ,KJ,KT,K9s-K5s,QJ,QT,Q9s-Q7s,JT,J9s,J8s,T9s-54s",
            "QQ,JTs",
            "JJ,87s",
            "TT,65s",
        ],
        "a",
    );
    cfg.tree.rake_pct = 0.05;
    cfg.tree.rake_cap = 1.5;
    paired(cpu(cfg, Storage::Compressed, Algorithm::Dcfr), 3);
}

/// How far the card may be from the processor in how often a hand takes an action at the
/// first decision. Rounding grows from round to round: on a flop of these tests the
/// processor ends up to 0.0135 away from itself after 50 rounds, when the pot moves by
/// less than one part in a million. An RX 9070 XT ends 0.0105 away from it there, and is
/// as close to equilibrium.
fn apart() -> f64 {
    if crate::device::is_amd() {
        0.02
    } else {
        0.01
    }
}

fn converge(s: &mut Mw4Solver, g: &mut Mw4GpuSolver) -> Mw4Solver {
    let board = s.spot.config.board.clone();
    let algo = s.algo;
    let iso = s.uses_isomorphism();
    let raked = s.spot.config.tree.rake_pct > 0.;
    let start = s.progress().exploit_pct_pot;
    let mut worst = 0f64;
    let mut last = 0f64;
    for k in 1..=200 {
        assert!(s.iterate());
        assert!(g.iterate().unwrap());
        if k % 10 != 0 {
            continue;
        }
        let a = s.progress();
        let b = g.progress().unwrap();
        let (ev, br, pct) = diff(&a, &b);
        worst = worst.max(ev).max(br).max(pct);
        last = a.exploit_pct_pot;
        eprintln!(
            "CURVE {board} {algo:?} {k} {} {} ev={ev:e} br={br:e} pct={pct:e}",
            last, b.exploit_pct_pot
        );
        assert_eq!(last <= 0.499, b.exploit_pct_pot <= 0.499, "{a:?} {b:?}");
        // Check the evaluator separately from the training paths at
        // every point. Keep the same tight bound even during a spike
        // in best response on the raked bet/raise tree.
        let cpu_eval = g.to_cpu().unwrap().progress();
        let (e, d, x) = diff(&cpu_eval, &b);
        eprintln!("MW4_RECHECK {k} {e:e} {d:e} {x:e}");
        assert!(e.max(d).max(x) < 3e-5, "{cpu_eval:?} {b:?}");
        // During training, account for the scale of a large gap. On
        // the raked tree even rounding the rake to a nearby float on
        // the CPU can move a mixed action by several percentage points.
        let extra = if raked && last > 0.499 { 0.02 } else { 0. };
        assert!(
            ev < 0.02 && br < 0.02 + extra * a.exploit_chips && pct < 0.05 + extra * last,
            "{a:?} {b:?}"
        );
        if last <= 0.499 {
            eprintln!(
                "MW4_TARGET {}",
                serde_json::json!({
                    "board":board, "algorithm":format!("{algo:?}"), "iso":iso,
                    "locked":!s.locks.is_empty(), "rounds":k,
                    "hands":s.spot.hands.each_ref().map(Vec::len),
                    "rake":s.spot.config.tree.rake_pct,
                    "icm":s.spot.config.tree.icm.is_some(),
                    "pko":s.spot.config.tree.icm.as_ref().is_some_and(|p|p.bounties.is_some()),
                    "compressed":s.storage==Storage::Compressed,
                    "cpu_ev":a.evs, "gpu_ev":b.evs,
                    "cpu_gaps":a.gaps, "gpu_gaps":b.gaps,
                    "cpu_pct":last, "gpu_pct":b.exploit_pct_pot
                })
            );
            break;
        }
    }
    let mut other = g.to_cpu().unwrap();
    let play = if raked {
        // On the raked river the CPU parts from itself just as far when the
        // rake cap moves by one part in ten million: up to 0.056 at the root
        // after 50 rounds, 0.089 after 100. By round 400 the gaps agree again.
        check_play(s, &other, 0.1, 0.01)
    } else {
        check_play(s, &other, apart(), 0.02)
    };
    let mix = root_mix(s)
        .into_iter()
        .zip(root_mix(&other))
        .map(|(x, y)| (x - y).abs())
        .fold(0., f64::max);
    eprintln!("MW4_ROOT_MIX {mix:e}");
    assert!(mix < 0.005);
    // Verify the exact strategy used for Browse with the independent
    // double-precision CPU evaluator, not another GPU walk.
    let after = other.progress();
    let (ev, br, pct) = diff(&after, &g.progress().unwrap());
    eprintln!(
        "MW4_DOWNLOAD {}",
        serde_json::json!({"ev":ev, "br":br, "pct":pct})
    );
    assert!(ev.max(br).max(pct) < 3e-5, "download: {ev} {br} {pct}");
    assert!(after.exploit_pct_pot <= 0.499);
    // Inspect the unnormalized stores too. A fallback to uniform play
    // must not hide a non-finite regret, prediction or strategy weight.
    other.validate_checkpoint().unwrap();
    let label = if s.locks.is_empty() {
        "convergence"
    } else {
        "locked convergence"
    };
    eprintln!("{label} {board} {algo:?} iso={iso} rounds={} gap {start} -> {last} worst={worst:e} play={play:e}",s.iteration());
    assert!(last <= 0.499 && last < start);
    other
}

#[test]
fn convergence_with_rake_and_unlocked_prizes() {
    // See the same stopping rule through a raked cash game, capped
    // calls with side pots, and a winner-dependent knockout bonus.
    // Use asymmetric weighted ranges on both sides of the 64-hand
    // tournament cutoff, including a river with a raise.
    for (board, hands, icm, pko, algo) in [
        ("Ks9d4c2h8d", 100, false, false, Algorithm::Dcfr),
        ("Ks9d4c2h8d", 100, true, false, Algorithm::PcfrPlus),
        ("Ks9d4c2h8d", 150, true, true, Algorithm::Dcfr),
        ("Ks9d4c2h", 16, false, false, Algorithm::PcfrPlus),
        ("Ks9d4c2h", 16, true, false, Algorithm::Dcfr),
        ("Ks9d4c2h", 16, true, true, Algorithm::PcfrPlus),
    ] {
        let mut cfg = sample_config(board, hands, if board.len() == 10 { "2.5x" } else { "" });
        if icm {
            cfg.tree.stacks = [3., 6., 9., 9.];
            cfg.tree.icm = Some(prizes(pko));
        } else {
            cfg.tree.rake_pct = 0.045;
            cfg.tree.rake_cap = 1.25;
        }
        let storage = if algo == Algorithm::Dcfr {
            Storage::F32
        } else {
            Storage::Compressed
        };
        let mut s = cpu(cfg, storage, algo);
        let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
        converge(&mut s, &mut g);
    }
}

#[test]
fn convergence_with_all_three_lock_modes() {
    for board in ["Ks9s4s2s8s", "Ks9s4s2s", "Ks9s4s"] {
        for algo in [Algorithm::Dcfr, Algorithm::PcfrPlus] {
            let ranges = ["AcAd,7h6h", "QcQd,JhTh", "JcJd,8h7h", "TcTd,6h5h"];
            let mut cfg = config(board, ranges, "a");
            cfg.tree.stacks = [3., 6., 9., 9.];
            cfg.tree.icm = Some(prizes(true));
            let storage = if algo == Algorithm::Dcfr {
                Storage::Compressed
            } else {
                Storage::F32
            };
            let mut s = cpu(cfg, storage, algo);
            three_locks(&mut s);
            let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
            let synced = converge(&mut s, &mut g);
            assert_eq!(s.locks, synced.locks);
        }
    }
}

#[test]
fn convergence_and_suit_modes_all_streets() {
    // Money solves stop by the same measured target, never wall time.
    for board in ["Ks9s4s2s8s", "Ks9s4s2s", "Ks9s4s"] {
        for iso in [true, false] {
            for algo in [Algorithm::Dcfr, Algorithm::PcfrPlus] {
                let storage = if algo == Algorithm::Dcfr {
                    Storage::F32
                } else {
                    Storage::Compressed
                };
                let mut s = cpu(config(board, SYMMETRIC, "a"), storage, algo);
                assert!(s.spot.group.len() > 1);
                s.set_use_isomorphism(iso).unwrap();
                let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
                let mut other = converge(&mut s, &mut g);
                if !iso {
                    continue;
                }
                other.ensure_symmetric();
                s.ensure_symmetric();
                s.set_use_isomorphism(false).unwrap();
                other.set_use_isomorphism(false).unwrap();
                check_play(&s, &other, apart(), 0.02);
                drop(g);
                // Unlocking the stabilizer must retain all representatives'
                // prediction blocks as well as cumulative strategies.
                let mut full = Mw4GpuSolver::from_solver(&other).unwrap();
                assert!(s.iterate());
                assert!(full.iterate().unwrap());
                full.sync_to_cpu(&mut other).unwrap();
                check_play(&s, &other, apart(), 0.02);
                let (ev, br, pct) = diff(&s.progress(), &full.progress().unwrap());
                assert!(
                    ev.max(br) < 0.02 && pct < 0.05,
                    "after suit switch {ev} {br} {pct}"
                );
            }
        }
    }
}

#[test]
fn locked_stores_survive_engine_and_predictor_switches() {
    for storage in [Storage::F32, Storage::Compressed] {
        // A CPU river always completes. Use a turn so both engines can
        // stop before their first write, at the same prediction switch.
        let mut cfg = config("Ks9d4c2h", RANGES, "a");
        cfg.tree.stacks = [12., 18., 32., 32.];
        cfg.tree.icm = Some(prizes(true));
        let mut s = cpu(cfg, storage, Algorithm::PcfrPlus);
        for _ in 0..3 {
            s.iterate();
        }
        s.lock_node(&[], LockMode::Freeze).unwrap();
        let raw = |s: &Mw4Solver| {
            let node = &s.spot.tree.nodes[0];
            let at = node.offset as usize;
            let n = node.actions.len() * s.spot.hands[0].len();
            let data = |store: &Store| {
                let mut out = vec![];
                match store {
                    Store::F32(v) => {
                        out.extend(v.as_slice()[at..at + n].iter().map(|x| x.to_bits()))
                    }
                    Store::U16 { q, scale } => {
                        out.push(scale.as_slice()[node.block as usize].to_bits());
                        out.extend(q.as_slice()[at..at + n].iter().copied().map(u32::from));
                    }
                    Store::I16 { q, scale } => {
                        out.push(scale.as_slice()[node.block as usize].to_bits());
                        out.extend(q.as_slice()[at..at + n].iter().map(|&x| x as u32));
                    }
                }
                out
            };
            (data(&s.regrets), data(&s.strat), s.pred.as_ref().map(data))
        };
        let before = raw(&s);
        let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
        for _ in 0..4 {
            g.iterate().unwrap();
        }
        g.sync_to_cpu(&mut s).unwrap();
        assert_eq!(raw(&s), before, "locked block changed");
        assert!(s.unlock_node(&[]).unwrap());
        let unlocked = bytes(&mut s);
        assert!(g.sync_to_cpu(&mut s).is_err());
        assert!(bytes(&mut s) == unlocked);
        for algo in [Algorithm::Dcfr, Algorithm::PcfrPlus] {
            let mut g = Mw4GpuSolver::with_budget(&s, algo, u64::MAX).unwrap();
            s.algo = algo;
            // STOP immediately after changing the algorithm still has to
            // create or discard the prediction store exactly as on CPU.
            assert!(!s.iterate_until(&|| true));
            assert!(!g.iterate_until(&|| true).unwrap());
            assert!(bytes(&mut s) == bytes(&mut g.to_cpu().unwrap()));
            for _ in 0..4 {
                s.iterate();
                g.iterate().unwrap();
            }
            let synced = g.to_cpu().unwrap();
            assert_eq!(synced.pred.is_some(), algo == Algorithm::PcfrPlus);
            check_play(&s, &synced, 1e-3, 1e-3);
            let (ev, br, pct) = diff(&s.progress(), &g.progress().unwrap());
            assert!(
                ev.max(br).max(pct) < 1e-4,
                "after algorithm switch {ev} {br} {pct}"
            );
        }
    }
}

fn three_locks(s: &mut Mw4Solver) {
    s.lock_node(
        &[],
        LockMode::Range {
            freqs: vec![0.4, 0.6],
        },
    )
    .unwrap();
    s.lock_node(&[PathStep::Action { index: 0 }], LockMode::Freeze)
        .unwrap();
    s.lock_node(
        &[PathStep::Action { index: 0 }, PathStep::Action { index: 0 }],
        LockMode::Hands {
            edits: vec![HandEdit {
                combo: "JcJd".into(),
                freqs: vec![1., 0.],
            }],
        },
    )
    .unwrap();
    assert!(!s.uses_isomorphism());
}

#[test]
fn locked_icm_turn_and_compressed_cash_flop() {
    for board in ["Ks9s4s2s", "Ks9s4s"] {
        let turn = board.len() == 8;
        let mut cfg = config(board, SYMMETRIC, "a");
        let (storage, algo) = if turn {
            cfg.tree.stacks = [3., 6., 9., 9.];
            cfg.tree.icm = Some(prizes(true));
            (Storage::F32, Algorithm::Dcfr)
        } else {
            cfg.tree.rake_pct = 0.05;
            cfg.tree.rake_cap = 1.5;
            (Storage::Compressed, Algorithm::PcfrPlus)
        };
        let mut s = cpu(cfg, storage, algo);
        three_locks(&mut s);
        paired(s, 3);
    }
}

/// Deterministic subsets of a broad preflop range. Different weights and
/// membership by seat, overlaps and blockers retained, exactly n each.
pub(super) fn sample_config(board: &str, n: usize, raise: &str) -> Mw4SpotConfig {
    let source =
        HandRange::parse("22+,AT+,A9s-A2s,KQ,KJ,KT,K9s-K5s,QJ,QT,Q9s-Q7s,JT,J9s,J8s,T9s-54s")
            .unwrap();
    let dead = parse_cards(board).unwrap();
    let ranges: [String; NP] = std::array::from_fn(|p| {
        let mut seed = 41 + p as u32;
        let mut pool = Vec::new();
        for (i, &w) in source.weights.iter().enumerate() {
            if w == 0.0 {
                continue;
            }
            let (a, b) = combo_from_index(i);
            if dead.contains(&a) || dead.contains(&b) {
                continue;
            }
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            pool.push((
                seed,
                format!("{}:{}", combo_to_string(a, b), 20 + (seed >> 10) % 81),
            ));
        }
        pool.sort_unstable();
        assert!(pool.len() >= n);
        pool.into_iter()
            .take(n)
            .map(|(_, x)| x)
            .collect::<Vec<_>>()
            .join(",")
    });
    Mw4SpotConfig::new(
        board,
        ranges.each_ref().map(String::as_str),
        sample_tree(raise),
    )
}

pub(super) fn sample_tree(raise: &str) -> Mw4TreeConfig {
    let mut tree = Mw4TreeConfig::uniform(
        20.0,
        32.0,
        &parse_sizes("50").unwrap(),
        &parse_sizes(raise).unwrap(),
    );
    tree.max_raises = 1;
    tree
}

#[test]
fn narrow_turn_keeps_the_early_policy_and_accuracy_curve() {
    // At some river decisions the pot is won either way. Treating a
    // rounding residual as the only positive regret in round two used
    // to change the root strategy and the measured gap by round ten.
    // Sixteen hands also expose a very small genuine edge that a
    // generous rounding allowance can miss.
    for hands in [12, 16] {
        let mut s = cpu(
            sample_config("Ks9d4c2h", hands, ""),
            Storage::F32,
            Algorithm::Dcfr,
        );
        let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
        for k in 1..=10 {
            assert!(s.iterate());
            assert!(g.iterate().unwrap());
            if matches!(k, 3 | 5 | 10) {
                let other = g.to_cpu().unwrap();
                let (ev, br, pct) = diff(&s.progress(), &g.progress().unwrap());
                eprintln!("narrow turn {hands} hands round {k} EV={ev:e} BR={br:e} pct={pct:e}");
                assert!(ev.max(br).max(pct) < 1e-3);
                assert!(check_play(&s, &other, 1e-4, 1e-5) < 0.01);
            }
        }
    }
}

#[test]
fn cfvs_across_warp_and_block_boundaries() {
    // Exercise both sides of the subset and pair-table dispatches with
    // real blockers and ranks. Normalize the reaches so the comparison is
    // in chip units, independent of how many private deals are present.
    let mut count = 0;
    let mut worst = 0f64;
    for hands in [32, 33, 64, 65, 128, 129, 250] {
        for pko in [false, true] {
            let mut cfg = sample_config("Ks9d4c2h8d", hands, "");
            cfg.tree.stacks = [9., 3., 9., 6.];
            if pko {
                cfg.tree.icm = Some(prizes(true));
            } else {
                cfg.tree.rake_pct = 0.045;
                cfg.tree.rake_cap = 1.125;
            }
            let s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
            let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
            let (idx, id) = follow(&g, &[0, 0, 1, 1, 1, 1]);
            assert_eq!(
                g.nodes[id].kind,
                if pko { plan::ORDERED } else { plan::CHIPS }
            );
            let normalized = s.spot.weights.each_ref().map(|w| {
                assert_eq!(w.len(), hands);
                let sum: f64 = w.iter().sum();
                w.iter().map(|v| v / sum).collect::<Vec<_>>()
            });
            let w = normalized.each_ref().map(Vec::as_slice);
            for p in 0..NP {
                let mut expected = vec![0.; hands];
                eval::terminal_cfv(s.spot(), idx, 0, p, w, &mut expected).unwrap();
                let got = probe(&mut g, id, p, w);
                for (i, (&a, b)) in expected.iter().zip(got).enumerate() {
                    let err = (a - b).abs();
                    assert!(
                        err < 2e-5,
                        "seat {p} hand {i}/{hands} pko={pko}: {a} vs {b}"
                    );
                    worst = worst.max(err);
                    count += 1;
                }
            }
        }
    }
    eprintln!("{count} boundary CFVs, max abs {worst:e}");
}

#[test]
fn huge_pot_and_subnormal_reach_are_finite() {
    let mut cfg = config("2c2d2h2s3c", ["Ac4c", "Kd4d", "Ad5d,As5s", "Qh5h"], "");
    let k = 2f64.powi(970);
    cfg.tree.starting_pot *= k;
    cfg.tree.stacks = cfg.tree.stacks.map(|v| v * k);
    let s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
    let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
    let (idx, id) = follow(&g, &[0; NP]);
    let mixed = [1., f64::from_bits(1)];
    let mut w = s.spot.reach();
    w[2] = &mixed;
    for p in 0..NP {
        let mut expected = vec![0.; w[p].len()];
        eval::terminal_cfv(s.spot(), idx, 0, p, w, &mut expected).unwrap();
        for (a, b) in expected.iter().zip(probe(&mut g, id, p, w)) {
            assert!(
                b.is_finite() && ((b - a) / k).abs() < 1e-5,
                "{p}: {b} vs {a}"
            );
        }
    }
}

const ALL: &str = "22+,A2+,K2+,Q2+,J2+,T2+,92+,82+,72+,62+,52+,42+,32";

#[test]
fn all_four_full_ranges_with_sparse_and_broad_ties() {
    // On quads, many disjoint hands play the same kicker. On the other
    // board the sparse tie correction often suffices. Compare every row,
    // so the identical seat totals of symmetric ranges cannot hide an error.
    let mut count = 0;
    let mut worst = 0f64;
    for (board, iso) in [
        ("Ks9d4c2h8d", false),
        ("2s2h2d2c3s", false),
        ("2s2h2d2c3s", true),
    ] {
        let mut cfg = config(board, [ALL; NP], "");
        cfg.tree.rake_pct = 0.05;
        cfg.tree.rake_cap = 0.75;
        let mut s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
        s.set_use_isomorphism(iso).unwrap();
        let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
        let id = g.nodes.iter().position(|n| n.kind == plan::CHIPS).unwrap();
        let (idx, river) = g.origins[id];
        assert_eq!(river, 0);
        let reaches: [Vec<f64>; NP] = std::array::from_fn(|p| {
            let n = s.spot.hands[p].len();
            assert_eq!(n, 1081);
            (0..n)
                .map(|i| {
                    // A direct probe bypasses the policy that normally preserves suit twins.
                    let key = if iso {
                        let h = &s.spot.hands[p][i];
                        usize::from(rank(h.c1)) * 13 + usize::from(rank(h.c2))
                    } else {
                        i
                    };
                    ((key * 43 + 17 * p) % 101) as f64 / (50. * n as f64)
                })
                .collect()
        });
        if board == "2s2h2d2c3s" {
            let mirrors = s.spot.boards[0].mirrors.as_ref().unwrap();
            let symmetric = (0..NP).all(|p| {
                mirrors[p]
                    .iter()
                    .enumerate()
                    .all(|(i, &j)| reaches[p][i] == reaches[p][j])
            });
            assert_eq!(symmetric, iso);
        }
        let w = reaches.each_ref().map(Vec::as_slice);
        for p in 0..NP {
            let mut expected = vec![0.; w[p].len()];
            eval::terminal_cfv(s.spot(), idx, 0, p, w, &mut expected).unwrap();
            let got = probe(&mut g, id, p, w);
            for (i, (&a, b)) in expected.iter().zip(got).enumerate() {
                let err = (a - b).abs();
                assert!(
                    err < 3e-5,
                    "{board} iso={iso} seat {p} hand {i}: {a} vs {b}"
                );
                worst = worst.max(err);
                count += 1;
            }
        }
    }
    eprintln!("{count} full-range CFVs, max abs {worst:e}");
}

#[test]
fn one_full_range_and_three_short_ranges() {
    // All 47 choose 2 hero hands, including the final partial batch,
    // and a different number of valid opponents in each direction.
    // The first AK in a rank group can block AcKc even though a
    // sibling in the same group can tie it. Keep the union of ties.
    for game in [None, Some(prizes(true))] {
        let mut cfg = config("Ks9d4c2h8d", [ALL, "QQ,AcKc", "JJ,QsJh", "TT,6h5h"], "");
        cfg.tree.icm = game;
        let s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
        assert_eq!(s.spot.hands[0].len(), 1081);
        let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
        let a = s.progress();
        let b = g.progress().unwrap();
        let (ev, br, pct) = diff(&a, &b);
        assert!(ev.max(br).max(pct) < 3e-5, "{a:?} {b:?}");
    }
}

#[test]
fn large_tournament_chip_scales_do_not_overflow_the_reach_product() {
    // At this chip scale a finite prize times the lifted reaches would
    // overflow even on a check-down. Test each tournament pricing path.
    let k = 2f64.powi(970);
    for first in ["Ac4c", "66+,ATs+,KQ", "44+,AT+,KQ,JT,98s"] {
        let mut cfg = config("2c2d2h2s3c", [first, "Kd4d", "Ad5d,As5s", "Qh5h"], "");
        cfg.tree.starting_pot *= k;
        cfg.tree.stacks = cfg.tree.stacks.map(|v| v * k);
        let mut icm = prizes(false);
        icm.others = vec![10. * k];
        icm.payouts = vec![1.];
        cfg.tree.icm = Some(icm);
        let s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
        let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
        let a = s.progress();
        let b = g.progress().unwrap();
        assert!(a.evs.iter().any(|v| v.abs() > 1e290));
        for (x, y) in a.evs.into_iter().zip(b.evs) {
            assert!(
                y.is_finite() && ((x - y) / k).abs() < 1e-5,
                "{x:?} vs {y:?}"
            );
        }
    }
}

// A spread of high and low cards at the exact hand counts used to
// switch the cash kernels. Step 137 visits all 1326 combos once.
pub(super) fn wide_range(board: &str, hands: usize, seat: usize) -> String {
    let dead = parse_cards(board).unwrap();
    (0..crate::cards::NUM_COMBOS)
        .map(|i| combo_from_index((137 * i + 89 * seat) % crate::cards::NUM_COMBOS))
        .filter(|(a, b)| !dead.contains(a) && !dead.contains(b))
        .take(hands)
        .map(|(a, b)| combo_to_string(a, b))
        .collect::<Vec<_>>()
        .join(",")
}

#[test]
fn shared_pair_tables_start_after_the_short_range_turn_kernel() {
    for width in [32, 33] {
        let cfg = sample_config("Ks9d4c2h", width, "");
        let mut s = cpu(cfg, Storage::Compressed, Algorithm::PcfrPlus);
        s.lock_node(
            &[],
            LockMode::Range {
                freqs: vec![0.4, 0.6],
            },
        )
        .unwrap();
        assert_eq!(share_pairs(s.spot()), width == 33);
        paired(s, 4);
    }
}

#[test]
fn shared_pair_tables_across_river_widths() {
    let board = "Ks9d4c2h8d";
    let mut count = 0;
    let mut worst = 0f64;
    for width in [79, 80, 128, 129, 250, 320, 321, 512, 513, 1081] {
        let ranges: [String; NP] = std::array::from_fn(|p| wide_range(board, width - p * 7, p));
        let mut cfg = config(board, ranges.each_ref().map(String::as_str), "a");
        cfg.tree.rake_pct = 0.045;
        cfg.tree.rake_cap = 1.25;
        cfg.tree.stacks = [4., 7., 8., 10.];
        let mut s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
        s.set_use_isomorphism(false).unwrap();
        let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
        assert_eq!(g.params.stride as usize, width);
        let shared = width >= 80;
        let rows: [Vec<f64>; NP] = std::array::from_fn(|p| {
            (0..s.spot.hands[p].len())
                .map(|j| ((17 * j + 23 * p) % 103) as f64 / (103 * width) as f64)
                .collect()
        });
        let reach = rows.each_ref().map(Vec::as_slice);
        for p in 0..NP {
            assert_eq!(!g.jobs[p][plan::SHARED_PAIRS].is_empty(), shared);
            let one = 1 << p;
            let fold = g
                .nodes
                .iter()
                .position(|n| n.kind == plan::FOLD && n.live == one)
                .unwrap();
            let two = g
                .nodes
                .iter()
                .position(|n| n.kind == plan::CHIPS && n.live == (one | 1 << ((p + 1) % NP)))
                .unwrap();
            for id in [0, fold, two] {
                assert_eq!(
                    plan::work_list(&g.nodes[id], share_pairs(&g.spot)) == plan::SHARED_PAIRS,
                    shared
                );
                let mut expected = eval::compatible_mass(s.spot(), 0, p, reach).unwrap();
                if id != 0 {
                    let (idx, river) = g.origins[id];
                    eval::terminal_cfv(s.spot(), idx, river, p, reach, &mut expected).unwrap();
                }
                let got = probe(&mut g, id, p, reach);
                if matches!(width, 321 | 1081) {
                    // Independently price the same case one hand at a time.
                    let use_pairs = std::mem::replace(&mut g.use_pairs, false);
                    let other = probe(&mut g, id, p, reach);
                    g.use_pairs = use_pairs;
                    for (a, b) in expected.iter().zip(other) {
                        assert!((a - b).abs() < 2e-5);
                    }
                }
                for (i, (a, b)) in expected.into_iter().zip(got).enumerate() {
                    let err = (a - b).abs();
                    assert!(err < 2e-5, "{width} {id} seat {p} hand {i}: {a} vs {b}");
                    worst = worst.max(err);
                    count += 1;
                }
            }
        }
        if width == 250 {
            paired(s, 4);
        }
    }
    eprintln!("{count} shared-pair CFVs, max abs {worst:e}");
}

// The ranked kernel consumes gross receipts during a solve. A direct
// net terminal probe alone would test only its per-hand fallback.
#[test]
fn shared_ranks_preserve_individual_blockers() {
    let mut count = 0;
    let mut ranked = 0;
    let mut worst = 0f64;
    for (board, width, iso) in [
        ("Ks9d4c2h8d", 150, false),
        ("Ks9d4c2h8d", 511, false),
        ("Ks9d4c2h8d", 512, false),
        ("As5d5s5cKh", 640, false),
        ("AcKc3c4c6c", 768, false),
        ("2s2h2d2c3s", 1081, true),
    ] {
        let ranges = if width == 150 {
            sample_config(board, width, "").ranges
        } else {
            std::array::from_fn(|p| wide_range(board, width, p))
        };
        let mut cfg = config(board, ranges.each_ref().map(String::as_str), "50");
        cfg.tree.rake_pct = 0.045;
        cfg.tree.rake_cap = 1.25;
        cfg.tree.stacks = [100.; NP];
        let mut s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
        s.set_use_isomorphism(iso).unwrap();
        let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
        let rows: [Vec<f64>; NP] = std::array::from_fn(|p| {
            s.spot.hands[p]
                .iter()
                .enumerate()
                .map(|(i, h)| {
                    let key = if iso {
                        usize::from(rank(h.c1)) * 13 + usize::from(rank(h.c2))
                    } else {
                        i
                    };
                    ((key * 43 + 17 * p) % 101) as f64 / (50. * width as f64)
                })
                .collect()
        });
        let reach = rows.each_ref().map(Vec::as_slice);
        for p in 0..NP {
            assert!(g.share_ranks[p]);
            for live in [7, 11, 13, 14, 15] {
                if live & (1 << p) == 0 {
                    continue;
                }
                let id = g
                    .nodes
                    .iter()
                    .position(|n| n.kind == plan::CHIPS && n.live == live)
                    .unwrap();
                let (idx, b) = g.origins[id];
                let table = s.spot.payoffs.tables[idx].as_ref().unwrap();
                assert_eq!(table.base[p] + s.spot.tree.nodes[idx].put[p], 0.);
                assert!(table.pots.iter().all(|pot| u32::from(pot.eligible) == live));
                let mut expected = vec![0.; width];
                eval::gross(s.spot(), idx, b, p, reach, &mut expected);
                let got = probe_mode(&mut g, id, p, reach, 0);
                if g.use_pairs && g.share_ranks[p] {
                    ranked += got.len();
                }
                for (i, (&e, &v)) in expected.iter().zip(&got).enumerate() {
                    let err = (e - v).abs();
                    assert!(
                        err < 3e-5,
                        "{board} width={width} {live} {p} hand {i}: {e} vs {v}"
                    );
                    count += 1;
                    worst = worst.max(err);
                }
            }
        }
        drop(g);
        if width == 512 {
            paired(s, 3);
        }
    }
    assert_eq!(count, 16 * (150 + 511 + 512 + 640 + 768 + 1081));
    eprintln!("{count} gross showdown CFVs, max abs {worst:e}, grouped {ranked}");
}

// Deliberately keep legal probability on hundreds of heroes even
// when the opponents' dominant hands collide. Check the conditional
// prices too: an all-zero result would pass a raw absolute tolerance.
#[test]
fn shared_pairs_on_dense_sparse_and_nearly_blocked_ranges() {
    let mut worst = 0f64;
    let mut conditional = 0f64;
    let mut count = 0;
    for board in ["Ks9d4c2h8d", "AsKsQsJsTs", "2c2d2h2s3c"] {
        for width in [321, 512, 768, 1024, 1081] {
            let ranges: [String; NP] = std::array::from_fn(|p| {
                wide_range(board, if width == 1081 { width } else { width - p * 23 }, p)
            });
            let mut cfg = config(board, ranges.each_ref().map(String::as_str), "a");
            cfg.tree.stacks = [5.25, 8., 11., 15.25];
            cfg.tree.rake_pct = 0.043;
            cfg.tree.rake_cap = 1.30;
            let mut s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
            s.set_use_isomorphism(false).unwrap();
            let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
            // Check-down on the same board gives one common eligible set.
            let four = g
                .origins
                .iter()
                .enumerate()
                .position(|(id, &(idx, _))| {
                    let n = &s.spot.tree.nodes[idx];
                    g.nodes[id].kind == plan::CHIPS
                        && n.live == 15
                        && n.put.iter().all(|&v| v == n.put[0])
                })
                .unwrap();
            let patterns = if width == 1081 { 4 } else { 2 };
            for pattern in 0..patterns {
                let rows: [Vec<f64>; NP] = std::array::from_fn(|p| {
                    let fixed = parse_cards(["", "Kc8c", "Ah8c", "JcTc"][p]).unwrap();
                    let rare = parse_cards("7d6h").unwrap();
                    s.spot.hands[p]
                        .iter()
                        .enumerate()
                        .map(|(i, h)| {
                            let weight =
                                ((17 * i + 31 * p + 7) % 997) as f64 / (997 * width) as f64;
                            let is = |cards: &[u8]| cards.contains(&h.c1) && cards.contains(&h.c2);
                            match pattern {
                                0 => weight,
                                1 if (37 * i + 41 * p).is_multiple_of(5) => weight,
                                1 => 0.,
                                _ if p == 0 => weight,
                                _ if is(&fixed) => 1.,
                                _ if p == 2 && is(&rare) => {
                                    if pattern == 2 {
                                        1e-22
                                    } else {
                                        1e-202
                                    }
                                }
                                _ => 0.,
                            }
                        })
                        .collect()
                });
                let reach = rows.each_ref().map(Vec::as_slice);
                for p in 0..NP {
                    let one = 1 << p;
                    let two = one | 1 << ((p + 1) % NP);
                    let fold = g
                        .nodes
                        .iter()
                        .position(|n| n.kind == plan::FOLD && n.live == one)
                        .unwrap();
                    let hu = g
                        .nodes
                        .iter()
                        .position(|n| n.kind == plan::CHIPS && n.live == two)
                        .unwrap();
                    let mass = eval::compatible_mass(s.spot(), 0, p, reach).unwrap();
                    if pattern >= 2 && p == 0 {
                        assert!(mass.iter().filter(|v| **v > 0.).count() > 655);
                        assert!(mass.iter().copied().fold(0., f64::max) < 1e-20);
                    }
                    for id in [0, fold, hu, four] {
                        let mut expected = mass.clone();
                        let (idx, b) = g.origins[id];
                        if id == four {
                            eval::gross(s.spot(), idx, b, p, reach, &mut expected);
                        } else if id != 0 {
                            eval::terminal_cfv(s.spot(), idx, b, p, reach, &mut expected).unwrap();
                        }
                        let mode = if id == four { 0 } else { 2 };
                        let got = probe_mode(&mut g, id, p, reach, mode);
                        for (i, (&e, &v)) in expected.iter().zip(&got).enumerate() {
                            let delta = (e - v).abs();
                            assert!(
                                delta < 3e-5,
                                "{board} {width} {p} {id} {i} pattern={pattern} {e} vs {v}"
                            );
                            let err = if mass[i] > 0. {
                                (e / mass[i] - v / mass[i]).abs()
                            } else {
                                assert_eq!(v, 0.);
                                0.
                            };
                            assert!(
                                err < 5e-5,
                                "{board} {width} {p} {id} {i} pattern={pattern} norm {} err {err}",
                                mass[i]
                            );
                            worst = worst.max(delta);
                            conditional = conditional.max(err);
                            count += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(count, 446_304);
    eprintln!("{count} wide shared-pair CFVs, max abs {worst:e}, conditional {conditional:e}");
}

// A royal flush on board gives a second, combinatorial oracle for
// near-cancellation. The two main hands cannot both be dealt. Blocking
// both of them with the hero leaves only products of two small weights.
#[test]
fn full_ranges_contesting_one_card() {
    let board = "AsKsQsJsTs";
    let all = wide_range(board, 1081, 0);
    let mut s = cpu(
        config(board, [&all; NP], "a"),
        Storage::F32,
        Algorithm::Dcfr,
    );
    s.set_use_isomorphism(false).unwrap();
    let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
    // Each seat already contributed 5 bb to the pot.
    let find = |live, put| {
        g.origins
            .iter()
            .enumerate()
            .position(|(id, &(idx, _))| {
                let n = &s.spot.tree.nodes[idx];
                g.nodes[id].kind >= plan::FOLD && n.live == live && n.put == put
            })
            .unwrap()
    };
    let fold = find(1, [15., 5., 5., 5.]);
    let heads_up = find(3, [15., 15., 5., 5.]);
    let four = find(15, [5.; NP]);
    let main = [parse_cards("Kc8c").unwrap(), parse_cards("Ah8c").unwrap()];
    let mut count = 0;
    let mut worst = 0f64;
    let mut conditional = 0f64;
    for tail in [1e-202, 1e-60, 1e-13, 1e-9] {
        let mut rows: [Vec<f64>; NP] = std::array::from_fn(|_| vec![1. / 1081.; 1081]);
        for (seat, cards) in main.iter().enumerate() {
            for (w, h) in rows[seat + 1].iter_mut().zip(&s.spot.hands[seat + 1]) {
                *w = if cards.contains(&h.c1) && cards.contains(&h.c2) {
                    1.
                } else {
                    tail
                };
            }
        }
        let reach = rows.each_ref().map(Vec::as_slice);
        for (id, price) in [(0, 1.), (fold, 30.), (heads_up, 20.), (four, 5.)] {
            let got = probe_mode(&mut g, id, 0, reach, 0);
            for (i, (&v, h)) in got.iter().zip(&s.spot.hands[0]).enumerate() {
                let free = main
                    .iter()
                    .filter(|cards| !cards.contains(&h.c1) && !cards.contains(&h.c2))
                    .count();
                // 45 cards beside the hero. All-tail deals use
                // C(45,2) C(43,2) C(41,2). Each allowed main hand
                // adds (1 - tail) in place of its uniform tail.
                let mass = (990. * tail + free as f64 * (1. - tail)) * 903. * tail * 820. / 1081.;
                let delta = (v - price * mass).abs();
                let err = if mass > 0. {
                    (v / mass - price).abs()
                } else {
                    assert_eq!(v, 0.);
                    0.
                };
                assert!(err < 5e-5, "node={id} hand={i} tail={tail:e} v={v:e} mass={mass:e} price={price} err={err:e}");
                worst = worst.max(delta);
                conditional = conditional.max(err);
                count += 1;
            }
        }
    }
    assert_eq!(count, 17_296);
    eprintln!("{count} contested card CFVs, max abs {worst:e}, conditional {conditional:e}");
}

#[test]
fn shared_pairs_distinguish_blocked_hands_from_rare_survivors() {
    let board = "2c2d2h2s3c";
    let first = wide_range(board, 250, 0);
    let cfg = config(board, [&first, "KcKd", "Ah8c,7c7d", "8c4d,5s6s"], "a");
    let mut s = cpu(cfg, Storage::Compressed, Algorithm::PcfrPlus);
    s.set_use_isomorphism(false).unwrap();
    let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
    assert!(!g.jobs[0][plan::SHARED_PAIRS].is_empty());
    let two = g
        .nodes
        .iter()
        .position(|n| n.kind == plan::CHIPS && n.live == 3)
        .unwrap();
    let eight = parse_cards("8c").unwrap()[0];
    let has_eight = |p: usize| {
        s.spot.hands[p]
            .iter()
            .map(|h| h.c1 == eight || h.c2 == eight)
            .collect::<Vec<_>>()
    };
    let a: Vec<_> = has_eight(2)
        .into_iter()
        .map(|has| if has { 1. } else { 0. })
        .collect();
    for tiny in [0., 1e-22, 1e-202] {
        let b: Vec<_> = has_eight(3)
            .into_iter()
            .map(|has| if has { 1. } else { tiny })
            .collect();
        let mut w = s.spot.reach();
        w[2] = &a;
        w[3] = &b;
        let mass = eval::compatible_mass(s.spot(), 0, 0, w).unwrap();
        assert_eq!(mass.iter().any(|&v| v > 0.), tiny > 0.);
        let mut net = vec![0.; mass.len()];
        eval::terminal_cfv(s.spot(), g.origins[two].0, 0, 0, w, &mut net).unwrap();
        for (id, expected) in [(0, &mass), (two, &net)] {
            let got = probe(&mut g, id, 0, w);
            for (i, (&value, &scale)) in expected.iter().zip(&mass).enumerate() {
                if scale > 0. {
                    assert!(
                        (got[i] / scale - value / scale).abs() < 3e-5,
                        "{tiny} {i} {id}"
                    );
                } else {
                    assert_eq!(got[i], 0.);
                }
            }
        }
    }
    paired(s, 4);
}

// Shift each aligned region independently and guard both ends. This also
// detects a kernel that infers an address from its neighbour instead of
// using the supplied offset. The extra allocation is for this test only.
fn guarded_rounds(mut s: Mw4Solver) {
    // Both halves of a guard are NaNs if read as weights or CFVs.
    const GUARD: [u64; 32] = [0x7fc0_f00d_7fc0_cafe; 32];
    let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
    let mut input = vec![0u64; g.mem.data.len()];
    g.mem.get(0, &mut input).unwrap();
    g.synchronize().unwrap();
    // These transfers would fit the overall device buffer but not the
    // target region. No word in the original solve may change.
    assert!(g.mem.table(0..8, &[0u64; 2]).is_err());
    assert!(g.mem.table(0..16, &[1u64]).is_err());
    assert!(g.mem.table(1..9, &[1u64]).is_err());
    assert!(g.mem.table(0..0, &[1u64]).is_err());
    for offset in [4, g.device_bytes(), u64::MAX - 7] {
        assert!(g.mem.put(offset, &[1.0f32]).is_err());
        assert!(g.mem.get(offset, &mut [0u64]).is_err());
    }
    let mut after = vec![0u64; input.len()];
    g.mem.get(0, &mut after).unwrap();
    g.synchronize().unwrap();
    assert!(input == after);
    drop(after);
    let o = &mut g.params.at;
    let immutable = o.deals..o.reaches;
    let fields = [
        &mut o.nodes,
        &mut o.deals,
        &mut o.work,
        &mut o.prices,
        &mut o.cards,
        &mut o.lookup,
        &mut o.neighbors,
        &mut o.conflicts,
        &mut o.triangles,
        &mut o.incident,
        &mut o.links,
        &mut o.groups,
        &mut o.ranks,
        &mut o.order,
        &mut o.mirrors,
        &mut o.perms,
        &mut o.inv_mass,
        &mut o.locks,
        &mut o.reaches,
        &mut o.values,
        &mut o.partials,
        &mut o.regrets,
        &mut o.sums,
        &mut o.pred,
        &mut o.r_scale,
        &mut o.s_scale,
        &mut o.p_scale,
    ];
    assert_eq!(size_of::<Offsets>(), fields.len() * 8);
    let mut tables = Vec::new();
    let mut guards = Vec::new();
    let mut data = Vec::new();
    let mut from = 0;
    for offset in fields {
        let at = (*offset / 8) as usize;
        if immutable.contains(&(from as u64 * 8)) && from < at {
            tables.push((data.len(), from..at));
        }
        data.extend_from_slice(&input[from..at]);
        guards.push(data.len());
        data.extend(GUARD);
        *offset = (data.len() * 8) as u64;
        from = at;
    }
    data.extend_from_slice(&input[from..]);
    guards.push(data.len());
    data.extend(GUARD);
    let peak = g.device_bytes() + (data.len() * 8) as u64;
    check_budget(peak, vram_budget_bytes().unwrap()).unwrap();
    g.mem.data = g.mem.stream.clone_htod(&data).unwrap();
    let mut damage = |device: &Mw4GpuSolver| {
        device.mem.get(0, &mut data).unwrap();
        device.synchronize().unwrap();
        guards
            .iter()
            .position(|&i| data[i..i + GUARD.len()] != GUARD)
            .or_else(|| {
                tables
                    .iter()
                    .position(|(i, original)| {
                        data[*i..*i + original.len()] != input[original.clone()]
                    })
                    .map(|i| i + guards.len())
            })
    };
    // Negative control. A valid write to a guard must be detected.
    let middle = guards.len() / 2;
    let word = (guards[middle] * 8) as u64;
    g.mem.put(word, &[GUARD[0] ^ 1]).unwrap();
    assert_eq!(damage(&g), Some(middle));
    g.mem.put(word, &[GUARD[0]]).unwrap();
    assert_eq!(damage(&g), None);
    // A bad write wholly inside a read-only table would miss both guards.
    let (at, original) = &tables[0];
    let addr = *at as u64 * 8;
    let original = input[original.start];
    g.mem.put(addr, &[original ^ 1]).unwrap();
    assert_eq!(damage(&g), Some(guards.len()));
    g.mem.put(addr, &[original]).unwrap();
    assert_eq!(damage(&g), None);
    for _ in 0..2 {
        assert!(s.iterate() && g.iterate().unwrap());
        assert_eq!(damage(&g), None);
    }
    let (ev, br, pct) = diff(&s.progress(), &g.progress().unwrap());
    assert!(ev.max(br).max(pct) < 1e-5);
    assert!(strategy_diff(&s, &g.to_cpu().unwrap()) < 1e-4);
    assert_eq!(damage(&g), None);
}

#[test]
fn guarded_device_regions_survive_both_passes() {
    guarded_rounds(cpu(
        config("Ks9s4s2s", SYMMETRIC, "a"),
        Storage::F32,
        Algorithm::Dcfr,
    ));
    let mut locked = cpu(
        config("Ks9d4c2h8d", SYMMETRIC, "a"),
        Storage::Compressed,
        Algorithm::PcfrPlus,
    );
    three_locks(&mut locked);
    guarded_rounds(locked);
    for width in [33, 129, 321, 1081] {
        let board = "Ks9d4c2h8d";
        let ranges: [String; NP] = std::array::from_fn(|p| wide_range(board, width - p, p));
        let cfg = config(board, ranges.each_ref().map(String::as_str), "a");
        guarded_rounds(cpu(cfg, Storage::F32, Algorithm::Dcfr));
    }
    for width in [20, 50, 65, 129] {
        let mut cfg = sample_config("Ks9d4c2h8d", width, "");
        cfg.tree.stacks = [9., 3., 9., 6.];
        cfg.tree.icm = Some(prizes(true));
        guarded_rounds(cpu(cfg, Storage::Compressed, Algorithm::PcfrPlus));
    }
    // Both pivot layouts, unequal rows, and absent edges at the crossover.
    for width in [255, 257, PIVOT_HANDS, PIVOT_HANDS + 1, 512, 513, 1081] {
        let board = "Ks9d4c2h8d";
        let first = wide_range(board, width, 0);
        let mut cfg = config(board, [&first, "QQ,ATs", "JJ,98s", "TT,AKs"], "a");
        cfg.tree.icm = Some(prizes(true));
        guarded_rounds(cpu(cfg, Storage::F32, Algorithm::Dcfr));
    }
}

#[test]
fn dense_tournament_pots_and_later_board() {
    // Unequal, nonuniform ranges. Compare every seat, including folded
    // seats. Use a later board as well as root rivers, so a missing
    // board offset in an ordered lookup cannot pass this test.
    let mut count = 0;
    let mut worst = 0f64;
    for (board, width, pko) in [
        ("Ks9d4c2h8d", 1081, true),
        ("2c2d2h2s3c", 513, false),
        ("Ks9d4c2h8d", 490, false),
        ("Ks9d4c2h", 157, true),
    ] {
        let ranges: [String; NP] = std::array::from_fn(|p| {
            wide_range(board, if width == 1081 { width } else { width - 13 * p }, p)
        });
        let mut cfg = config(board, ranges.each_ref().map(String::as_str), "a");
        cfg.tree.stacks = [9., 3., 9., 6.];
        cfg.tree.icm = Some(prizes(pko));
        let mut s = cpu(cfg, Storage::Compressed, Algorithm::PcfrPlus);
        s.set_use_isomorphism(false).unwrap();
        let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
        let rows: [Vec<_>; NP] = std::array::from_fn(|p| {
            let len = s.spot.hands[p].len();
            (0..len)
                .map(|i| ((17 * i + 31 * p + 7) % 997) as f64 / (997 * len) as f64)
                .collect()
        });
        let reach = rows.each_ref().map(Vec::as_slice);
        for (kind, live) in [
            (plan::WINNERS, 4),
            (plan::WINNERS, 2),
            (plan::ORDERED, 4),
            (plan::ORDERED, 3),
        ] {
            let id = g
                .nodes
                .iter()
                .rposition(|n| n.kind == kind && n.live.count_ones() == live)
                .unwrap();
            let (idx, run) = g.origins[id];
            if board.len() == 8 {
                assert_ne!(run, 0);
            }
            for p in 0..NP {
                let mut expected = vec![0.; reach[p].len()];
                eval::terminal_cfv(s.spot(), idx, run, p, reach, &mut expected).unwrap();
                for (i, (a, b)) in expected
                    .into_iter()
                    .zip(probe(&mut g, id, p, reach))
                    .enumerate()
                {
                    let err = (a - b).abs();
                    assert!(err < 2e-5, "{board} {idx} seat {p} hand {i}: {a} vs {b}");
                    worst = worst.max(err);
                    count += 1;
                }
            }
        }
    }
    eprintln!("{count} dense prize CFVs, max abs {worst:e}");
}

#[test]
fn tournament_cuts_near_the_cancellation_threshold() {
    // Both ranges fight for a free card. Then put that card in the
    // strongest hero hand, with one and with both opponents concentrated.
    let patterns = std::iter::once(CutWeights::Base)
        .chain([11, 23, 37, 48, 57, 79].map(CutWeights::Offset))
        .chain((0..20).map(|i| CutWeights::Fractional(89 + i * 41)));
    for pattern in patterns {
        check_concentrated_cuts("2c2d3h3s4d5h6c6d7h7s8c8h", [true, true], pattern);
        let deck = match pattern {
            CutWeights::Fractional(_) => "Kd2d3h3s4d5h6c6d7h7s8c8h",
            _ => "Kc2d3h3s4d5h6c6d7h7s8c8h",
        };
        // Swapping R and S moves the blocker from the enumerated hand
        // to the pair table. The two paths have different roundoff.
        for focus in [[true, false], [false, true], [true, true]] {
            check_concentrated_cuts(deck, focus, pattern);
        }
    }
    // Removing Kc can reveal a second collision on 2c. Before the
    // hero's blockers there may be no card common to both main ranges.
    for seed in [7, 10, 19, 28, 37, 48, 91, 110, 210, 257, 392, 446] {
        for focus in [[true, false], [false, true], [true, true]] {
            check_concentrated_cuts(
                "Kc2c3h3s4d5h6c6d7h7s8c8h",
                focus,
                CutWeights::TwoCards(seed),
            );
        }
    }
    // A longer tail stresses the payout sweep even with a well
    // conditioned total mass. A king in hero's hand removes the main
    // support, leaving a second conflict on the three of hearts.
    for seed in [73, 104, 819] {
        for focus in [[true, false], [false, true], [true, true]] {
            check_concentrated_cuts(
                "Kd3h2c2d2s3s3d4d4h4s5d5s6c6h6d6s7d7s8c8s",
                focus,
                CutWeights::TwoCards(seed),
            );
        }
    }
}

// Vary the missing hands independently of the size of the small tail.
// The last two families also probe between consecutive powers of two.
#[derive(Clone, Copy, Debug)]
enum CutWeights {
    Base,
    Offset(usize),
    Fractional(usize),
    TwoCards(usize),
}

impl CutWeights {
    fn weight(self, i: usize, p: usize, focus: bool, holds: [bool; 2], exp: i32) -> f64 {
        let (zero, mut value, factor) = match self {
            Self::Base => (
                (i + p).is_multiple_of(5),
                ((i * 43 + p * 19) % 103) as f32 / 103.,
                1.,
            ),
            Self::Offset(k) => (
                (3 * i + p + k).is_multiple_of(7),
                ((i * (27 + k) + p * 29 + k * 31 + (i * 3 + p) % 11) % 127) as f32 / 127.,
                1.,
            ),
            Self::Fractional(k) | Self::TwoCards(k) => (
                (i + 2 * p + k).is_multiple_of(3 + k % 11),
                ((i * (47 + k) + p * 37 + k * 31 + (i * 3 + p) % 17) % 239) as f32 / 239.,
                1. + ((k * 3 + p * 7) % 17) as f32 * 0.058,
            ),
        };
        let tail = if let Self::TwoCards(k) = self {
            let primary = focus && holds[0];
            if focus && !primary {
                value *= 2f32.powi(-1 - (k % 4) as i32);
            }
            !primary && !holds[1]
        } else {
            focus && !holds[0]
        };
        f64::from(if zero {
            0.
        } else if tail {
            value * 2f32.powi(-exp) * factor
        } else {
            value
        })
    }
}

fn check_concentrated_cuts(deck: &str, focus: [bool; 2], pattern: CutWeights) {
    use crate::multiway4::payoff::Prizes;
    // Q has a set of nines. Only a set of kings can beat Q.
    // Enumerate their legal pairs directly, including zero-weight
    // combos and tails near the cutoff for positive repricing.
    let board = "Ks9d4c2h8d";
    let cards = parse_cards(deck).unwrap();
    let mut pairs = Vec::new();
    for (i, &a) in cards.iter().enumerate() {
        for &b in &cards[..i] {
            pairs.push(combo_to_string(a, b));
        }
    }
    let range = pairs.join(",");
    // Use the same card graph on Q, but zero all but one of its
    // hands on this line. Exercise the ranked cash kernel as well.
    let other = format!("{range},9c9h");
    let kings = parse_cards("KcKdKh").unwrap();
    let nines = parse_cards("9c9h").unwrap();
    let mut max_gross = 0f64;
    let mut max_heads_up = 0f64;
    let mut worst = 0f64;
    let mut max_mass_error = 0f64;
    for width in [150, PIVOT_HANDS + 1, 1081] {
        let wide = wide_range(board, width, 0);
        let mut hands = wide.split(',').collect::<Vec<_>>();
        let top = combo_to_string(kings[0], kings[1]);
        if !hands.contains(&top.as_str()) {
            hands[0] = &top;
        }
        let wide = hands.join(",");
        let mut cfg = config(board, [&wide, &other, &range, &range], "a");
        let mut cash = cpu(cfg.clone(), Storage::F32, Algorithm::Dcfr);
        cash.set_use_isomorphism(false).unwrap();
        let mut root = Mw4GpuSolver::from_solver(&cash).unwrap();
        cfg.tree.icm = Some(prizes(true));
        let mut s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
        s.set_use_isomorphism(false).unwrap();
        let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
        let (idx, id) = follow(&g, &[0, 0, 1, 1, 1, 1]);
        let table = s.spot.payoffs.tables[idx].as_ref().unwrap();
        let Some(Prizes::Winners(pay)) = &table.prizes else {
            panic!()
        };
        let price = pay[1 << 1][0];
        assert!(price.abs() > 0.1);
        let hands = &s.spot.hands;
        assert_eq!(hands[0].len(), width);
        let pivot = (1u64 << nines[0]) | (1u64 << nines[1]);
        let q = hands[1]
            .iter()
            .map(|h| f64::from(h.mask == pivot))
            .collect::<Vec<_>>();
        assert_eq!(q.iter().sum::<f64>(), 1.);
        let (_, showdown) = follow(&root, &[0, 0, 1, 1, 1, 1]);
        // Only Q calls. R and S still hold two cards apiece. The same
        // legal pairs now price the heads-up fast path and a 40-chip pot.
        let (_, heads_up) = follow(&root, &[1, 1, 0, 0]);
        assert!(root.share_ranks[0]);
        for exp in [3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 16, 22] {
            let rows = [2, 3].map(|p| {
                hands[p]
                    .iter()
                    .enumerate()
                    .map(|(i, h)| {
                        let holds = [cards[0], cards[1]].map(|c| h.mask & (1 << c) != 0);
                        pattern.weight(i, p, focus[p - 2], holds, exp)
                    })
                    .collect::<Vec<_>>()
            });
            let mut legal = Vec::new();
            for (a, &x) in hands[2].iter().zip(&rows[0]) {
                for (b, &y) in hands[3].iter().zip(&rows[1]) {
                    if a.mask & b.mask == 0 {
                        legal.push((pivot | a.mask | b.mask, x * y));
                    }
                }
            }
            let reach = s.spot.reach();
            let rows: eval::Reach<'_> = [reach[0], &q, &rows[0], &rows[1]];
            let got = probe(&mut g, id, 0, rows);
            let compatible = probe(&mut root, 0, 0, rows);
            let gross = probe_mode(&mut root, showdown, 0, rows, 0);
            let called = probe_mode(&mut root, heads_up, 0, rows, 0);
            let mut per_chip = 0f64;
            let mut error = 0f64;
            let mut relative = 0f64;
            for ((((h, v), m), chips), hu) in hands[0]
                .iter()
                .zip(got)
                .zip(compatible)
                .zip(gross)
                .zip(called)
            {
                let mass = legal
                    .iter()
                    .filter(|(m, _)| h.mask & m == 0)
                    .map(|(_, w)| w)
                    .sum::<f64>();
                if mass == 0. {
                    assert_eq!(v, 0.);
                    assert_eq!(m, 0.);
                    assert_eq!(chips, 0.);
                    assert_eq!(hu, 0.);
                } else {
                    let wins = kings.contains(&h.c1) && kings.contains(&h.c2);
                    let value = if wins { pay[1][0] } else { price };
                    let payout = if wins { 60. } else { 0. };
                    assert!(v.is_finite() && m.is_finite() && chips.is_finite());
                    assert!(hu.is_finite());
                    let called_pot = if wins { 40. } else { 0. };
                    max_heads_up = max_heads_up.max((hu / mass - called_pot).abs());
                    per_chip = per_chip.max((chips / mass - payout).abs());
                    error = error.max((v / mass - value).abs());
                    relative = relative.max((m / mass - 1.).abs());
                }
            }
            max_gross = max_gross.max(per_chip);
            worst = worst.max(error);
            max_mass_error = max_mass_error.max(relative);
        }
    }
    eprintln!(
        "{deck}, {pattern:?}, focus {focus:?}, max conditional {worst:e} mass {max_mass_error:e} gross {max_gross:e} heads-up {max_heads_up:e}"
    );
    assert!(
        max_mass_error < 5e-6,
        "max relative mass error {max_mass_error:e}"
    );
    assert!(max_gross < 5e-5, "max gross error {max_gross:e}");
    assert!(max_heads_up < 5e-5, "max heads-up error {max_heads_up:e}");
    assert!(worst < 5e-5, "max conditional error {worst:e}");
}

#[test]
fn rank_pivot_keeps_a_tie_blocked_only_by_its_first_hand() {
    // Exactly one of Q's two AA combos can chop with R. Try both R
    // hands so this also tests a blocked first representative if the
    // sort order changes. The rank kernel must price the other combo.
    let board = "Ks9d4c2h8d";
    for width in [PIVOT_HANDS, PIVOT_HANDS + 1] {
        let wide = wide_range(board, width, 0);
        for r in ["AcAd", "AhAs"] {
            let mut cfg = config(board, [&wide, "AcAd,AhAs", r, "QcJh"], "a");
            cfg.tree.icm = Some(prizes(true));
            let s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
            let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
            let (idx, id) = follow(&g, &[0, 0, 1, 1, 1, 1]);
            assert_eq!(g.nodes[id].kind, plan::WINNERS);
            assert_eq!(g.params.stride as usize, width);
            let reach = s.spot.reach();
            let mut expected = vec![0.; width];
            eval::terminal_cfv(s.spot(), idx, 0, 0, reach, &mut expected).unwrap();
            assert!(expected.iter().any(|v| v.abs() > 0.1));
            for (a, b) in expected.iter().zip(probe(&mut g, id, 0, reach)) {
                assert!((a - b).abs() < 3e-5, "{width} {r}: {a} vs {b}");
            }
        }
    }
}

#[test]
fn pivot_tiles_distinguish_no_deal_from_a_rare_deal() {
    // The board does not play. Seat two blocks the dominant
    // holding of seat three. Some wide-seat hands also block the tail.
    // The rank-independent board-chop shortcut cannot satisfy this test.
    let board = "Ks9d4c2h8d";
    for hands in [
        65,
        128,
        129,
        256,
        257,
        PIVOT_HANDS,
        PIVOT_HANDS + 1,
        490,
        512,
        513,
        1081,
    ] {
        let wide = wide_range(board, hands, 0);
        let mut cfg = config(board, [&wide, "AcAh", "Ad7c", "7c6d,7h6h:1e-22"], "a");
        cfg.tree.icm = Some(prizes(true));
        let s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
        let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
        let (idx, id) = follow(&g, &[0, 0, 1, 1, 1, 1]);
        assert_eq!(g.params.stride, hands as u32);
        assert_eq!(g.nodes[id].kind, plan::WINNERS);
        assert_eq!(g.nodes[id].lock, plan::NONE);
        let reach = s.spot.reach();
        let mass = eval::compatible_mass(s.spot(), 0, 0, reach).unwrap();
        let mut exact = vec![0.; hands];
        eval::terminal_cfv(s.spot(), idx, 0, 0, reach, &mut exact).unwrap();
        let got = probe(&mut g, id, 0, reach);
        assert!(mass.contains(&0.));
        assert!(mass.iter().any(|&v| v > 0. && v < 1e-20));
        for (i, &m) in mass.iter().enumerate() {
            if m == 0. {
                assert_eq!(got[i], 0.);
            } else {
                let err = (got[i] - exact[i]).abs() / m;
                assert!(err < 3e-5, "{hands} hand {i}, {err:e} conditional error");
            }
        }
        let no_tail = reach[3]
            .iter()
            .map(|&v| if v < 1. { 0. } else { v })
            .collect::<Vec<_>>();
        let mut blocked = reach;
        blocked[3] = &no_tail;
        assert!(probe(&mut g, id, 0, blocked).iter().all(|&v| v == 0.));
    }
}

#[test]
fn all_weak_orders_with_a_wide_pko_table() {
    use crate::multiway4::payoff::Prizes;
    let mut worst = 0f64;
    let mut checked = 0;
    // The first table takes the one-short-stack correction. The second
    // needs both ordered comparisons. Check all 75 possible ties and
    // rankings independently of any floating-point sum in the CPU CFV,
    // for the hand pivots as well as the full-range rank pivots.
    for (range, widths) in [
        ("22+,J4s,Q4s,K4s,A4s", 65..=128),
        (
            "22+,J4s,Q4s,K4s,A4s,AT+,KQ,KJ,KT,QJ,QT,JT,T9,98,87,76,65",
            257..=512,
        ),
        (ALL, 1081..=1081),
    ] {
        for (stacks, deep) in [([3., 9., 9., 9.], 0b1110), ([3., 6., 9., 9.], 0)] {
            let mut cfg = config("2c2d2h2s3c", [range; NP], "a");
            cfg.tree.stacks = stacks;
            cfg.tree.icm = Some(prizes(true));
            let mut s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
            s.set_use_isomorphism(false).unwrap();
            let width = s.spot.hands[0].len();
            assert!(widths.contains(&width), "range has {width} hands");
            let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
            let (idx, id) = follow(&g, &[0, 0, 1, 1, 1, 1]);
            let table = s.spot.payoffs.tables[idx].as_ref().unwrap();
            let Some(Prizes::Ordered(prices)) = &table.prizes else {
                panic!()
            };
            assert_eq!(prices.len(), 75);
            let at = ["c", "d", "h", "s"].map(|suit| {
                ["J", "Q", "K", "A"].map(|k| {
                    let cards = parse_cards(&format!("{k}{suit}4{suit}")).unwrap();
                    s.spot.hands[0]
                        .iter()
                        .position(|h| cards.contains(&h.c1) && cards.contains(&h.c2))
                        .unwrap()
                })
            });
            assert_eq!(g.nodes[id].count, deep);
            for (rank, price) in prices {
                let rows: [Vec<_>; NP] = std::array::from_fn(|p| {
                    let mut row = vec![0.; width];
                    row[at[p][rank[p] as usize]] = 1.;
                    row
                });
                let w = rows.each_ref().map(Vec::as_slice);
                for p in 0..NP {
                    let got = probe(&mut g, id, p, w)[at[p][rank[p] as usize]];
                    let err = (got - price[p]).abs();
                    assert!(err < 3e-6, "{rank:?} seat {p}: {got} vs {}", price[p]);
                    worst = worst.max(err);
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 3 * 2 * 75 * NP);
    eprintln!("{checked} ordered price CFVs, max abs {worst:e}");
}

#[test]
fn wide_pko_with_a_shared_blocker_and_tiny_tails() {
    use crate::multiway4::payoff::Prizes;
    // On a royal board all live players tie. Give each opponent unit
    // weight with the special card and a tiny weight otherwise.
    let mut cfg = config("AsKsQsJsTs", [ALL; NP], "a");
    cfg.tree.stacks = [9., 3., 9., 6.];
    cfg.tree.icm = Some(prizes(true));
    let mut s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
    s.set_use_isomorphism(false).unwrap();
    let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
    let card = parse_cards("8c").unwrap()[0];
    let mut count = 0;
    let mut worst = 0f64;
    let mut conditional = 0f64;
    for (kind, live) in [(plan::WINNERS, 2), (plan::ORDERED, 3)] {
        let id = g
            .nodes
            .iter()
            .position(|n| n.kind == kind && n.live.count_ones() == live)
            .unwrap();
        let idx = g.origins[id].0;
        let mask = g.nodes[id].live;
        let table = s.spot.payoffs.tables[idx].as_ref().unwrap();
        let price = match table.prizes.as_ref().unwrap() {
            Prizes::Winners(t) => t[mask as usize],
            Prizes::Ordered(t) => t.iter().find(|(rank, _)| *rank == [0; NP]).unwrap().1,
        };
        // One survivor, one folded player. Neither should have a zero
        // price, which would mask a kernel dropping every legal deal.
        for p in [
            mask.trailing_zeros() as usize,
            mask.trailing_ones() as usize,
        ] {
            assert!(price[p].abs() > 1e-6);
            for tail in [0., 1e-60, 1e-13, 1e-9] {
                let weights: Vec<_> = s.spot.hands[p]
                    .iter()
                    .map(|h| {
                        if h.c1 == card || h.c2 == card {
                            1.
                        } else {
                            tail
                        }
                    })
                    .collect();
                let got = probe(&mut g, id, p, [weights.as_slice(); NP]);
                for (i, (&v, h)) in got.iter().zip(&s.spot.hands[p]).enumerate() {
                    // C(45,2) C(43,2) C(41,2) if all three hands have
                    // weight tail. The special card can occur once, with
                    // three choices of its owner and 44 partner cards.
                    let free = if h.c1 == card || h.c2 == card {
                        0.
                    } else {
                        132.
                    };
                    let mass = (990. * tail + free * (1. - tail)) * 903. * tail * 820. * tail;
                    let delta = (v - price[p] * mass).abs();
                    if mass == 0. {
                        assert_eq!(v, 0.);
                    } else {
                        let err = delta / mass;
                        assert!(
                            err < 3e-5,
                            "{kind} {p} hand {i}: {v} vs {}, mass={mass}",
                            price[p] * mass
                        );
                        conditional = conditional.max(err);
                    }
                    worst = worst.max(delta);
                    count += 1;
                }
            }
        }
    }
    eprintln!("{count} dense tail CFVs, max abs {worst:e}, max conditional {conditional:e}");
}

#[test]
fn failed_download_after_the_first_store_cannot_leave_twins_clean() {
    for (iso, storage, algo) in [
        (true, Storage::F32, Algorithm::Dcfr),
        (false, Storage::F32, Algorithm::Dcfr),
        (true, Storage::Compressed, Algorithm::PcfrPlus),
        (false, Storage::Compressed, Algorithm::PcfrPlus),
    ] {
        let mut s = cpu(config("Ks9s4s2s", SYMMETRIC, "a"), storage, algo);
        s.set_use_isomorphism(iso).unwrap();
        assert!(s.spot.group.len() > 1);
        assert!(s.iterate());
        s.ensure_symmetric();
        let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
        // On an unreduced tree mark one independent suit copy in the
        // store whose download will fail. Rebuilding twins indiscriminately
        // would overwrite it with its representative when saving.
        let independent = (!iso).then(|| {
            let n = g
                .nodes
                .iter()
                .find(|n| {
                    let i = n.board as usize;
                    n.kind < plan::CHANCE && n.count > 1 && s.spot.boards[i].canonical.0 != i
                })
                .unwrap();
            let j = n.offset as usize;
            match &mut s.strat {
                Store::F32(v) => v.as_mut_slice()[j] = 0.4375,
                Store::U16 { q, .. } => q.as_mut_slice()[j] = 23_457,
                _ => unreachable!(),
            }
            j
        });
        let before = bytes(&mut s);
        assert!(g.iterate().unwrap());
        // Regrets have been copied. Force the averages download to fail
        // the size check without issuing an out-of-bounds CUDA operation.
        g.params.at.sums = g.device_bytes() - 8;
        assert!(g.sync_to_cpu(&mut s).is_err());
        assert!(s.dirty);
        assert_eq!(s.iteration(), 1);
        let saved = bytes(&mut s);
        assert!(!s.dirty);
        assert!(before != saved);
        let mut loaded = Mw4Solver::load(&saved[..], 12_000_000, 1 << 30).unwrap();
        if let Some(j) = independent {
            match &loaded.strat {
                Store::F32(v) => assert_eq!(v.as_slice()[j], 0.4375),
                Store::U16 { q, .. } => assert_eq!(q.as_slice()[j], 23_457),
                _ => unreachable!(),
            }
        }
        assert!(bytes(&mut loaded) == saved);
    }
}

fn root_mix(s: &Mw4Solver) -> Vec<f64> {
    let spot = s.spot();
    let crate::multiway4::tree::Kind::Action(p) = spot.tree.nodes[0].kind else {
        return vec![];
    };
    let mass = s.compatible_mass(&[], p).unwrap();
    let mix: Vec<_> = s
        .average(0, 0)
        .chunks_exact(mass.len())
        .map(|row| {
            row.iter()
                .zip(&spot.weights[p])
                .zip(&mass)
                .map(|((&f, &w), &m)| f64::from(f) * w * m)
                .sum::<f64>()
                / spot.root_mass()
        })
        .collect();
    assert!((mix.iter().sum::<f64>() - 1.).abs() < 2e-6);
    mix
}

#[test]
fn mw4_ranked_blocked_and_nearly_blocked_z_seat_matches_cpu() {
    // Exercise mw4_ranked with multiple hero hands in the same rank group and
    // a sparse tie adjustment where hero blocks all (and separately nearly all)
    // of seat z's <= rank mass. Guard against sentinel corruption and FP32
    // cancellation in Ties::adjust<true>.
    let board = "Qs9d4c2h8d";
    let cfg = config(board, [ALL; NP], "");
    let s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
    let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
    assert!(g.use_pairs && g.share_ranks[0], "must exercise mw4_ranked");
    let id = g
        .nodes
        .iter()
        .position(|n| n.kind == plan::CHIPS && n.live == 15)
        .unwrap();
    let (idx, river) = g.origins[id];
    assert_eq!(river, 0);
    let table = s.spot.payoffs.tables[idx].as_ref().unwrap();
    assert_eq!(table.base[0] + s.spot.tree.nodes[idx].put[0], 0.);
    assert!(table.pots.iter().all(|pot| u32::from(pot.eligible) == 15));

    let find = |p: usize, label: &str| {
        let mut cs = parse_cards(label).unwrap();
        cs.sort_unstable();
        s.spot.hands[p]
            .iter()
            .position(|h| {
                let mut pair = [h.c1, h.c2];
                pair.sort_unstable();
                pair == cs.as_slice()
            })
            .unwrap()
    };
    let rank_of = |p: usize, idx: usize| {
        s.spot.boards[0].hands[p]
            .iter()
            .find(|h| usize::from(h.index) == idx)
            .unwrap()
            .rank
    };
    let ahkh = find(0, "AhKh");
    let ah = s.spot.hands[0][ahkh].c1;
    let kh = s.spot.hands[0][ahkh].c2;
    let ahkh_rank = rank_of(0, ahkh);
    let z_unblocked = find(1, "7c6c");
    assert!(rank_of(1, z_unblocked) < ahkh_rank);

    for tiny_unblocked in [0.0, 1e-4] {
        let mut reaches: [Vec<f64>; NP] = std::array::from_fn(|p| vec![0.0; s.spot.hands[p].len()]);
        for label in ["AhKh", "AdKd", "AcKc", "AsKs"] {
            reaches[0][find(0, label)] = 1.0;
        }
        // Seat 1 (z = d.side(0) for hero p = 0): ~50 hands containing Ah or Kh
        // with rank <= AhKh and varying weights to induce FP32 cancellation.
        let mut placed = 0usize;
        for (i, h) in s.spot.hands[1].iter().enumerate() {
            let hits_hero = h.c1 == ah || h.c2 == ah || h.c1 == kh || h.c2 == kh;
            if hits_hero && rank_of(1, i) <= ahkh_rank {
                reaches[1][i] = 1.0 + (placed as f64) / 49.0;
                placed += 1;
            }
        }
        assert!(placed >= 30, "expected many Ah/Kh hands in z, got {placed}");
        if tiny_unblocked > 0.0 {
            reaches[1][z_unblocked] = tiny_unblocked;
        }
        // Seats 2 & 3 (x, y): tying pair disjoint from AhKh at exact same rank.
        reaches[2][find(2, "AdKd")] = 1.0;
        reaches[3][find(3, "AcKc")] = 1.0;

        let w = reaches.each_ref().map(Vec::as_slice);
        let mass = eval::compatible_mass(s.spot(), river, 0, w).unwrap();
        let mut expected = vec![0.0; w[0].len()];
        eval::gross(s.spot(), idx, river, 0, w, &mut expected);
        // Gross probe (mode 0) exercises mw4_ranked's beside_hero and
        // Ties::adjust<true> path rather than falling back to mw4_repair.
        let got = probe_mode(&mut g, id, 0, w, 0);
        if tiny_unblocked == 0.0 {
            assert_eq!(mass[ahkh], 0.0);
            assert_eq!(expected[ahkh], 0.0);
            assert_eq!(
                got[ahkh], 0.0,
                "blocked z seat must produce exact 0 gross EV, got {}",
                got[ahkh]
            );
        } else {
            assert!(mass[ahkh] > 0.0);
            let cond_err = (got[ahkh] - expected[ahkh]).abs() / mass[ahkh];
            assert!(
                cond_err < 5e-5,
                "nearly blocked z seat mismatch: got {} vs expected {} (mass {}, cond_err {cond_err:e})",
                got[ahkh],
                expected[ahkh],
                mass[ahkh]
            );
        }
        for label in ["AdKd", "AcKc", "AsKs"] {
            let h = find(0, label);
            let err = (got[h] - expected[h]).abs();
            assert!(
                err < 5e-5,
                "sibling hero {label} mismatch: got {} vs expected {} (err {err:e})",
                got[h],
                expected[h]
            );
        }
    }
}

#[test]
fn huge_pot_with_betting_iterations_stays_finite() {
    let mut cfg = config(
        "2c2d2h2s3c",
        ["Ac4c,Ah4h", "Kd4d,Kh4d", "Ad5d,As5s", "Qh5h,Qd5d"],
        "50",
    );
    let k = 2f64.powi(970);
    cfg.tree.starting_pot *= k;
    cfg.tree.stacks = cfg.tree.stacks.map(|v| v * k);
    let s = cpu(cfg, Storage::F32, Algorithm::Dcfr);
    let mut g = Mw4GpuSolver::from_solver(&s).unwrap();
    for _ in 0..2 {
        assert!(g.iterate().unwrap());
    }
    let pr = g.progress().unwrap();
    assert!(pr.evs.iter().all(|v| v.is_finite()));
    assert!(pr.gaps.iter().all(|v| v.is_finite()));
    let mut back = g.to_cpu().unwrap();
    back.validate_checkpoint().unwrap();
}
