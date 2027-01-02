//! Games that could be set up before the straddle types were added must stay
//! exactly the same games: the same tree, and the same numbers after the same
//! number of CPU iterations. The trees' fingerprints below were recorded on
//! master 95e267aa7, before `PreflopConfig::straddle` existed.
//!
//! The solves' were recorded again on 2026-12-25: the CPU now adds up a pot
//! of several players in 32-bit floats and another order (`CoupledDeck::
//! equities`), which moves the last digits. That the numbers themselves
//! stayed is checked against the plain 64-bit pass in `multiway.rs`.
//! Those of the four games without learned flop values were recorded once more
//! on 2027-01-02, when skipping lines nobody plays was switched off for them
//! too (`PreflopSolver::prune`). With `PREFLOP_PRUNE=1` they give the numbers
//! from before.
//!
//! cargo test --release -p solver --test preflop_same_game
//!
//! Speed, same games (prints, compare two builds by hand):
//! cargo test --release -p solver --test preflop_same_game -- --ignored --nocapture

use std::{
    sync::{Arc, OnceLock},
    time::Instant,
};

use solver::preflop::{equity::EquityTable, PreflopConfig, PreflopSolver};

fn eq() -> Arc<EquityTable> {
    static TABLE: OnceLock<Arc<EquityTable>> = OnceLock::new();
    TABLE
        .get_or_init(|| {
            let p = concat!(env!("CARGO_MANIFEST_DIR"), "/../../cache/preflop_eq169.bin");
            let b = std::fs::read(p).unwrap();
            Arc::new(EquityTable::load_or_build(
                p,
                u32::from_le_bytes(b[..4].try_into().unwrap()),
            ))
        })
        .clone()
}

/// The games, written as the page sends them.
fn games() -> Vec<(&'static str, serde_json::Value)> {
    use serde_json::json;
    vec![
        (
            "heads-up 25 bb",
            json!({"positions":["SB","BB"],"posts":[0.5,1.0],"stack":25.0,"limp":true,
                "open_raises":[2.5],"raise_mults":[3.0],"max_raises":3,"add_allin":true,
                "allin_threshold":0.3,"realization":"raw"}),
        ),
        (
            "6 players 100 bb",
            json!({"positions":["UTG","HJ","CO","BTN","SB","BB"],"posts":[0,0,0,0,0.5,1.0],
                "stack":100.0,"limp":true,"open_raises":[2.5],"raise_mults":[3.0],"max_raises":3,
                "add_allin":false,"allin_threshold":0.3,"rake_pct":5.0,"rake_cap":3.0,
                "no_flop_no_drop":true,"realization":"static"}),
        ),
        (
            "6 players 100 bb, learned flop values",
            json!({"positions":["UTG","HJ","CO","BTN","SB","BB"],"posts":[0,0,0,0,0.5,1.0],
                "stack":100.0,"limp":false,"open_raises":[2.5],"raise_mults":[3.0],
                "raise_mults_oop":[4.0],"max_raises":3,"add_allin":false,"allin_threshold":0.3,
                "rake_pct":5.0,"rake_cap":3.0,"no_flop_no_drop":true,
                "realization":"leafnet","leaf_net":"v4","card_removal":true}),
        ),
        (
            "3 players, straddle on the button",
            json!({"positions":["BTN","SB","BB"],"posts":[2.0,0.5,1.0],"utg_straddle":true,
                "stack":40.0,"limp":true,"open_raises":[5.0],"raise_mults":[3.0],"max_raises":3,
                "add_allin":true,"allin_threshold":0.3,"realization":"raw"}),
        ),
        (
            "6 players 200 bb, UTG straddle, antes, unequal stacks",
            json!({"positions":["UTG","HJ","CO","BTN","SB","BB"],"posts":[2.0,0,0,0,0.4,1.0],
                "utg_straddle":true,"stack":200.0,"stacks":[200.0,150.0,200.0,80.0,200.0,120.0],
                "ante":0.1,"bb_ante":1.0,"limp":true,"open_raises":[5.0],"raise_mults":[3.0],
                "max_raises":2,"add_allin":false,"allin_threshold":0.3,"limper_extra":1.0,
                "caller_extra":1.0,"rake_pct":5.0,"rake_cap":2.2,"no_flop_no_drop":true,
                "realization":"static"}),
        ),
        (
            "8 players 200 bb, UTG straddle, learned flop values",
            json!({"positions":["UTG","UTG1","LJ","HJ","CO","BTN","SB","BB"],
                "posts":[2.0,0,0,0,0,0,0.4,1.0],"utg_straddle":true,"stack":200.0,"limp":false,
                "open_raises":[5.0],"raise_mults":[3.0],"raise_mults_oop":[4.0],"max_raises":2,
                "add_allin":false,"allin_threshold":0.3,"limper_extra":1.0,"caller_extra":1.0,
                "rake_pct":5.0,"rake_cap":2.2,"no_flop_no_drop":true,
                "realization":"leafnet","leaf_net":"v4","card_removal":true}),
        ),
    ]
}

struct Fnv(u64);
impl Fnv {
    fn new() -> Self {
        Fnv(0xcbf29ce484222325)
    }
    fn bytes(&mut self, b: &[u8]) {
        for &x in b {
            self.0 = (self.0 ^ x as u64).wrapping_mul(0x100000001b3);
        }
    }
    fn u(&mut self, v: u64) {
        self.bytes(&v.to_le_bytes());
    }
    fn f(&mut self, v: f64) {
        self.u(v.to_bits());
    }
}

/// Every node of the game: who acts, with what choices, for how much.
fn tree_print(s: &PreflopSolver) -> u64 {
    let mut h = Fnv::new();
    h.u(s.nodes.len() as u64);
    for nd in &s.nodes {
        h.u(nd.kind as u64);
        h.u(nd.actor as u64);
        h.u(nd.child_start as u64);
        h.f(nd.pot);
        nd.invested.iter().for_each(|&x| h.f(x));
        h.u(nd.live as u64);
        h.u(nd.winner as u64);
        nd.r.iter().for_each(|&x| h.u(x.to_bits() as u64));
        h.u(nd.data_off as u64);
        h.u(nd.aggressor as u64);
        nd.posf.iter().for_each(|&x| h.u(x.to_bits() as u64));
        h.u(nd.bucket as u64);
        h.u(nd.raises as u64);
        h.u(nd.raised as u64);
        for (amount, mask) in &nd.side_pots {
            h.f(*amount);
            h.u(*mask as u64);
        }
        for a in &nd.actions {
            h.bytes(a.kind.as_bytes());
            h.f(a.to);
            h.bytes(a.label.as_bytes());
        }
    }
    h.0
}

/// The solver's numbers (regrets and summed strategies) as they stand.
fn solve_print(s: &PreflopSolver) -> u64 {
    let (regrets, sums) = s.arena_snapshot();
    let mut h = Fnv::new();
    for x in regrets.iter().chain(&sums) {
        h.bytes(&x.to_bits().to_le_bytes());
    }
    h.0
}

const ITERATIONS: usize = 4;

fn prints(cfg: serde_json::Value) -> (usize, u64, u64) {
    let cfg: PreflopConfig = serde_json::from_value(cfg).unwrap();
    let mut s = PreflopSolver::new(cfg, eq()).unwrap();
    let tree = tree_print(&s);
    // the big game takes seconds per iteration: two are enough to tell
    let iterations = if s.nodes.len() > 50_000 {
        2
    } else {
        ITERATIONS
    };
    for _ in 0..iterations {
        s.iterate();
    }
    (s.nodes.len(), tree, solve_print(&s))
}

/// (nodes, tree fingerprint, fingerprint after the iterations) per game.
const RECORDED: [(usize, u64, u64); 6] = [
    (22, 0x3969b6a3b62a0013, 0x9072bb39723222dd), // heads-up 25 bb
    (83092, 0x881fc40c0c8c7df2, 0x5985e8452cb27054), // 6 players 100 bb
    (10331, 0xdba4b48afaa37bfb, 0x618c4975b2e8498a), // 6 players, learned flop values
    (130, 0x55f9f7cb30e214cd, 0x43b990c6f5354195), // 3 players, straddle on the button
    (11566, 0x4e1cf53d0112ca02, 0x935ac75c12a29371), // 6 players, UTG straddle, antes, stacks
    (12362, 0x02acaedf2b9e707c, 0x0d2bf84175b63604), // 8 players, UTG straddle, learned values
];

#[test]
fn games_from_before_straddle_types_are_unchanged() {
    let mut out = Vec::new();
    for (name, cfg) in games() {
        let got = prints(cfg);
        println!(
            "    ({}, 0x{:016x}, 0x{:016x}), // {name}",
            got.0, got.1, got.2
        );
        out.push((name, got));
    }
    for ((name, got), want) in out.iter().zip(RECORDED) {
        assert_eq!(*got, want, "{name}: the game or its solve changed");
    }
}

#[test]
#[ignore = "manual timing: prints build time and time per CPU iteration"]
fn timings() {
    for (name, cfg) in games() {
        let cfg: PreflopConfig = serde_json::from_value(cfg).unwrap();
        let mut builds = Vec::new();
        let mut s = None;
        for _ in 0..3 {
            let t = Instant::now();
            s = Some(PreflopSolver::new(cfg.clone(), eq()).unwrap());
            builds.push(t.elapsed().as_secs_f64() * 1e3);
        }
        let mut s = s.unwrap();
        for _ in 0..3 {
            s.iterate();
        }
        let mut iters = Vec::new();
        for _ in 0..15 {
            let t = Instant::now();
            s.iterate();
            iters.push(t.elapsed().as_secs_f64() * 1e3);
        }
        builds.sort_by(f64::total_cmp);
        iters.sort_by(f64::total_cmp);
        println!(
            "TIMING | {name} | nodes {} | build ms {:.1} | iteration ms {:.2}",
            s.nodes.len(),
            builds[builds.len() / 2],
            iters[iters.len() / 2]
        );
    }
}
