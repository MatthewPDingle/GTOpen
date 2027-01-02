//! Three players after the flop on the processor, to the last bit: however the
//! solver shares the work out, it has to end with the numbers of `Plain`, which
//! goes through a tree on one thread, branch by branch, and leaves none out.

use std::{ops::Range, sync::Arc};

use solver::{
    cards::permute_card,
    cfr::{Algorithm, Discounts},
    multiway::{
        eval::*, query::exploit_view, solver::Dealt, tree::*, MwSolver, MwSpot, MwSpotConfig,
    },
    query::{LockMode, PathStep},
    store::{quantize_i16, quantize_i16_unbiased, quantize_u16_unbiased, ArenaBuf, Storage, Store},
    tree::{parse_sizes, SENTINEL},
};

type Reach = [Vec<f32>; NP];
/// Whose values a walk finds, whether that player plays the best it can, and how
/// it learns, if it does. Where nobody learns all others play their averages.
type By = (usize, bool, Option<Discounts>);

struct Plain(MwSolver);

impl Plain {
    fn walk(&mut self, idx: u32, at: &Reach, dealt: Dealt, by: By) -> Vec<f32> {
        let (spot, (p, best, learns)) = (self.0.spot.clone(), by);
        let node = &spot.tree.nodes[idx as usize];
        let over = |node: &MwNode| node.live & (1 << p) == 0 && spot.icm.is_none();
        let (reach, nh) = ([&at[0][..], &at[1], &at[2]], at[p].len());
        let twins = spot.mirrors(p, dealt.as_slice());
        let twins = twins.filter(|_| self.0.use_isomorphism && learns.is_some());
        let first = |i: usize| twins.map_or(i, |twins| twins[i] as usize);
        let mirror = |vals: Vec<f32>| (0..nh).map(|i| vals[first(i)]).collect::<Vec<_>>();
        let mut out = vec![0f32; nh];
        if node.kind != KIND_ACTION || over(node) {
            if over(node) {
                folded_cfv::<f32>(&spot, node, p, reach, &mut out);
            } else if node.kind == KIND_CHANCE {
                out = self.deal(node, at, dealt, by);
            } else {
                terminal_cfv::<f32>(&spot, node, dealt.as_slice(), p, reach, &mut out, None);
            }
            return mirror(out);
        }
        let (na, actor) = (node.num_children as usize, node.player as usize);
        let (nh_a, from) = (at[actor].len(), node.data_offset as usize);
        let block = from..from + na * nh_a;
        let sums = read(&self.0.strat[actor], idx, block.clone(), 1.0);
        let sum = |a: usize, k: usize| sums[a * nh_a + k % nh_a].max(0.0);
        let all = |k: usize| (0..na).map(|a| sum(a, k)).sum::<f32>();
        let play = |k: usize| [1.0 / na as f32, sum(k / nh_a, k) / all(k)][(all(k) > 0.0) as usize];
        let mut sigma: Vec<f32> = (0..sums.len()).map(play).collect();
        match self.0.locks.get(&idx) {
            Some(lock) => sigma.copy_from_slice(lock),
            None if learns.is_some() => self.0.current_strategy(idx, node, &mut sigma),
            None => {}
        }
        let child = |a: usize| spot.tree.child(node, a);
        let mut vals = Vec::new();
        for (a, sig) in sigma.chunks_exact(nh_a).enumerate() {
            let mut below = at.clone();
            if actor != p || learns.is_some() {
                below[actor].iter_mut().zip(sig).for_each(|(r, s)| *r *= s);
            }
            vals.extend(self.walk(child(a), &below, dealt, by));
        }
        // a fold beside a showdown is priced with the weight that one finds
        let child = |a: usize| &spot.tree.nodes[child(a) as usize];
        let shown = (0..na).rfind(|&a| child(a).kind == KIND_TERM_SHOWDOWN);
        let met = (0..NP).all(|o| o == p || at[o].iter().any(|&x| x > 0.0));
        let folds = learns.is_some() && actor == p && met && over(child(0));
        if let Some(shown) = shown.filter(|_| folds).map(child) {
            let (dealt, mut mass) = (dealt.as_slice(), vec![0f32; nh]);
            terminal_cfv::<f32>(&spot, shown, dealt, p, reach, &mut out, Some(&mut mass));
            vals.splice(..nh, mirror(mass).iter().map(|m| -child(0).put[p] * m));
            out.fill(0.0);
        }
        let free = !self.0.locks.contains_key(&idx);
        for (k, &v) in vals.iter().enumerate() {
            let o = &mut out[k % nh];
            *o = match k {
                _ if actor != p => *o + v,
                _ if !free || !best => *o + sigma[k] * v,
                _ if k < nh => v,
                _ => o.max(v),
            };
        }
        if let Some(disc) = learns.filter(|_| actor == p && free) {
            let (s, n) = (&mut self.0, vals.len());
            let seed = ((s.iteration as u64) << 32) | idx as u64;
            let gain: Vec<f32> = (0..n).map(|k| vals[k] - out[k % nh]).collect();
            let was = read(&s.regrets[p], idx, block.clone(), 1.0);
            let kept = |r: f32| r * [disc.neg, disc.pos][(r > 0.0) as usize];
            let new: Vec<f32> = (0..n).map(|k| kept(was[k]) + gain[k]).collect();
            write(&mut s.regrets[p], idx, block.clone(), &new, seed);
            let was = read(&s.strat[p], idx, block.clone(), disc.strat);
            let new: Vec<f32> = (0..n).map(|k| was[k] + at[p][k % nh] * sigma[k]).collect();
            write(&mut s.strat[p], idx, block.clone(), &new, seed);
            let preds = s.preds.iter_mut().map(|preds| &mut preds[p]);
            preds.for_each(|preds| write_preds(preds, idx, block.clone(), &gain));
        }
        out
    }

    /// `walk` at a chance node: the cards that stand for others are played out,
    /// the others read off them.
    fn deal(&mut self, node: &MwNode, at: &Reach, dealt: Dealt, by: By) -> Vec<f32> {
        let (spot, p) = (self.0.spot.clone(), by.0);
        let mut swaps = spot.perms_fixing(dealt.as_slice());
        swaps.retain(|_| self.0.use_isomorphism);
        let (mut known, mut out) = (vec![vec![]; 52], vec![0f32; at[p].len()]);
        let child = |c: u8| spot.tree.children[node.children_start as usize + c as usize];
        for c in (0..52).filter(|&c| child(c) != SENTINEL && !dealt.contains(c)) {
            let (stands, swap) = spot.card_rep(c, &swaps);
            let left = |o: usize, i: usize| (spot.hands[o][i].mask & (1 << c) == 0) as u8 as f32;
            if stands == c {
                let left = |o: usize| (0..at[o].len()).map(|i| at[o][i] * left(o, i)).collect();
                known[c as usize] = self.walk(child(c), &[0, 1, 2].map(left), dealt.push(c), by);
            }
            for i in (0..out.len()).filter(|&i| left(p, i) > 0.0) {
                let twin = [spot.hand_perm[p][swap][i] as usize, i][(stands == c) as usize];
                out[i] += known[stands as usize][twin];
            }
        }
        let share = 1.0 / (44 - node.street) as f32;
        out.iter().map(|x| x * share).collect()
    }

    fn round(&mut self) {
        let (start, s) = (self.0.spot.weights.clone(), &mut self.0);
        s.iteration += 1;
        let disc = Discounts::multiway(s.algo, NP, s.spot.board.len(), s.iteration, 0);
        let mut learn = |p| self.walk(0, &start, Dealt::default(), (p, false, Some(disc)));
        (0..NP).for_each(|p| drop(learn(p)));
    }

    fn exploitability(&mut self) -> ([f64; NP], [f64; NP]) {
        let spot = self.0.spot.clone();
        let mut ev = |p: usize, best| {
            let vals = self.walk(0, &spot.weights, Dealt::default(), (p, best, None));
            let of = |i: usize| spot.weights[p][i] as f64 * vals[i] as f64;
            (0..vals.len()).map(of).sum::<f64>() / spot.root_triple_mass()
        };
        let evs = [0, 1, 2].map(|p| ev(p, false));
        (evs, [0, 1, 2].map(|p| (ev(p, true) - evs[p]).max(0.0)))
    }
}

/// The numbers of the decision `idx`, times `by`.
fn read(store: &Store, idx: u32, block: Range<usize>, by: f32) -> Vec<f32> {
    fn times<T: Copy + Into<f32>>(q: &[T], k: f32) -> Vec<f32> {
        q.iter().map(|&q| q.into() * k).collect()
    }
    let k = |scale: &ArenaBuf<f32>, full: f32| scale.as_slice()[idx as usize] / full * by;
    match store {
        Store::F32(b) => times(&b.as_slice()[block], by),
        Store::I16 { q, scale } => times(&q.as_slice()[block], k(scale, 32767.0)),
        Store::U16 { q, scale } => times(&q.as_slice()[block], k(scale, 65535.0)),
    }
}

/// Keeps them, 16 bits rounded as `seed` says.
fn write(store: &mut Store, idx: u32, block: Range<usize>, new: &[f32], seed: u64) {
    let most = new.iter().fold(0f32, |m, x| m.max(x.abs()));
    match store {
        Store::F32(b) => b.as_mut_slice()[block].copy_from_slice(new),
        Store::I16 { q, scale } => {
            let q = &mut q.as_mut_slice()[block];
            scale.as_mut_slice()[idx as usize] = quantize_i16_unbiased(new, most, q, seed);
        }
        Store::U16 { q, scale } => {
            let (q, seed) = (&mut q.as_mut_slice()[block], seed ^ 0xD1B5_4A32_D192_ED03);
            scale.as_mut_slice()[idx as usize] = quantize_u16_unbiased(new, most, q, seed);
        }
    }
}

/// Keeps predictions using deterministic rounding, matching `MwSolver::update_node`.
fn write_preds(store: &mut Store, idx: u32, block: Range<usize>, new: &[f32]) {
    let most = new.iter().fold(0f32, |m, x| m.max(x.abs()));
    match store {
        Store::F32(b) => b.as_mut_slice()[block].copy_from_slice(new),
        Store::I16 { q, scale } => {
            let q = &mut q.as_mut_slice()[block];
            scale.as_mut_slice()[idx as usize] = quantize_i16(new, most, q);
        }
        Store::U16 { .. } => unreachable!("predictions are signed"),
    }
}

/// All that was learned, bit by bit.
fn learned(s: &MwSolver) -> Vec<Vec<u64>> {
    fn bits<T: Copy + Default + Into<f64>>(b: &ArenaBuf<T>) -> Vec<u64> {
        b.as_slice().iter().map(|&x| x.into().to_bits()).collect()
    }
    let preds = s.preds.iter().flat_map(|preds| preds.iter());
    let all = s.regrets.iter().chain(&s.strat).chain(preds);
    let all = all.flat_map(|store| match store {
        Store::F32(b) => vec![bits(b)],
        Store::I16 { q, scale } => vec![bits(q), bits(scale)],
        Store::U16 { q, scale } => vec![bits(q), bits(scale)],
    });
    all.collect()
}

/// The values of the second player's hands, exploit view (exercising
/// `best_and_solved_values`), then the WHY split of the first decision, worked
/// out in steps of `turn` cards.
fn shown(s: &MwSolver, turn: usize) -> String {
    let w = [0, 1, 2].map(|p| &s.spot.weights[p][..]);
    let values = [true, false].map(|best| s.node_values(0, 1, w, Dealt::default(), best));
    let exploit = exploit_view(s, &[], 1).unwrap();
    let plan = s.reasons_plan(&[], None, None).unwrap();
    let kinds = |p: usize| (0..s.spot.hands[p].len() as u16).map(|i| i / 3).collect();
    let mut acc = s.reasons_acc(&plan, &[0, 1, 2].map(kinds)).unwrap();
    for from in (0..plan.len()).step_by(turn) {
        s.reasons_step(&plan, from..(from + turn).min(plan.len()), &mut acc);
    }
    format!("{values:?} {exploit:?} {:?}", s.reasons_finish(&plan, acc))
}

/// `how`: 16 bits (c), PCFR+ (p), CFR+ (r), no suit twins (n), a lock at the
/// first decision (l), a zero-frequency action lock forcing `fade` (z), a model
/// of the last player's play (m).
fn open(config: &MwSpotConfig, how: &str) -> MwSolver {
    let storage = [Storage::F32, Storage::Compressed][how.contains('c') as usize];
    let mut s = MwSolver::new(Arc::new(MwSpot::new(config.clone()).unwrap()), storage);
    s.use_isomorphism = !how.contains('n');
    if how.contains('p') {
        s.algo = Algorithm::PcfrPlus;
        s.iterate(); // makes room for what this one needs
        s.reset_arenas();
    } else if how.contains('r') {
        s.algo = Algorithm::CfrPlus;
    }
    if how.contains('z') {
        let na = s.spot.tree.nodes[0].num_children as usize;
        let mut freqs = vec![0.0; na];
        freqs[na - 1] = 1.0;
        let mode = LockMode::Range { freqs };
        s.lock_node(&[], mode, String::new()).unwrap();
    } else if how.contains('l') {
        let freqs = [3.0, 1.0, 2.0][..s.spot.tree.nodes[0].num_children as usize].to_vec();
        let (first, mode) = ([PathStep::Action { index: 0 }], LockMode::Range { freqs });
        s.lock_node(&first, mode, String::new()).unwrap();
    }
    if how.contains('m') {
        s.iterate();
        let model = r#"{"cbet": [40, 35, 30], "fold_to_bet": [15, 18, 20], "bet_size": "min"}"#;
        let model = serde_json::from_str(model).unwrap();
        s.lock_profile(2, &model, None).unwrap();
    }
    s
}

fn check(config: MwSpotConfig, how: &str, rounds: u32) {
    let mut plain = Plain(open(&config, how));
    (0..rounds).for_each(|_| plain.round());
    let (learns, checked) = (learned(&plain.0), plain.exploitability());
    let solve = |threads: usize| {
        let mut s = open(&config, how);
        (0..rounds).for_each(|_| s.iterate());
        assert!(learned(&s) == learns, "[{how}] on {threads} threads");
        assert_eq!(s.exploitability(), checked, "[{how}] on {threads} threads");
        s.ensure_symmetric();
        (learned(&s), shown(&s, 3 * threads + 1))
    };
    let mut seen = vec![solve(0)]; // from outside of any pool, as the server does it
    for threads in [1, 4, 8] {
        let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
        seen.push(pool.build().unwrap().install(|| solve(threads)));
    }
    assert!(seen.iter().all(|x| *x == seen[0]), "[{how}]");
}

fn spot(board: &str, stacks: [f64; NP], bets: &str, raises: &str) -> MwSpotConfig {
    let [bets, raises] = [bets, raises].map(|s| parse_sizes(s).unwrap());
    let mut tree = MwTreeConfig::uniform(30.0, stacks[0], &bets, &raises);
    tree.stacks = stacks;
    MwSpotConfig {
        board: board.into(),
        ranges: ["AA,QJs", "QQ,JTs", "77,A9s"].map(String::from),
        tree,
        seats: None,
    }
}

#[test]
fn rivers() {
    // many hands, most of them the mirror image of another
    let mut many = spot("Kh9h4h7h2h", [60.0; 3], "50 100", "a");
    many.ranges = ["22+,AQs+", "22+,KQs,76s", "55+,AT+"].map(String::from);
    check(many, "", 4);
    let river = |stacks| spot("Ks9d4c7h2s", stacks, "50 100", "a");
    check(river([90.0, 60.0, 12.0]), "cl", 6);
    check(river([90.0, 60.0, 12.0]), "cpz", 5);
    check(river([90.0, 60.0, 12.0]), "r", 5);
    let mut prizes = river([25.0, 60.0, 40.0]);
    let icm = r#"{"payouts": [40, 25, 15], "others": [15]}"#;
    prizes.tree.icm = serde_json::from_str(icm).unwrap();
    check(prizes, "cz", 4);
}

#[test]
fn turns() {
    let mut paired = spot("Ks9d4cKh", [20.0; 3], "60", "");
    (paired.tree.rake_pct, paired.tree.rake_cap) = (0.05, 3.0);
    check(paired, "cm", 3);
    let mut hearts = spot("Kh9h4h2h", [25.0, 20.0, 30.0], "60", "");
    let icm = r#"{"payouts": [40, 25, 15], "others": [15],
        "bounties": {"seats": [9, 3, 6], "elsewhere": 10, "paid": 0.5}}"#;
    hearts.tree.icm = serde_json::from_str(icm).unwrap();
    check(hearts.clone(), "cp", 3);
    check(hearts, "cpz", 3);
    let mut game = spot("Ks9d4c7h", [20.0; 3], "60", "");
    let gains = [[6.0, -3.0, -3.0], [-7.0, 10.0, -3.0], [-3.0, -3.0, 6.0]];
    game.tree.side_gains = Some(gains.map(Vec::from).to_vec());
    check(game, "nl", 3);
}

#[test]
fn a_flop() {
    let mut spot_asym = spot("Kh9h4h", [15.0; 3], "60", "");
    spot_asym.ranges = ["AsAd,8s7s", "QdQc,JsTs", "7s7d,AcQc"].map(String::from);
    // (only the first player bets, and only here: that is enough of a tree)
    spot_asym.tree.sizing[1..].fill_with(Default::default);
    spot_asym.tree.sizing[0][1..].fill_with(Default::default);
    check(spot_asym.clone(), "c", 2);
    check(spot_asym, "cz", 2);

    // Suit-symmetric flop (`suit_perms.len() > 1`): keep seat 0's bet on all
    // three streets so turn and river decision nodes have >= 2 actions and
    // non-uniform strategies. Verifies `ensure_symmetric()` actually populates
    // turn twins, nested rivers under turn twins, and twin rivers under fixed
    // representative turns with nontrivial hand permutations bit-for-bit.
    let mut sym = spot("Kh9h4c", [15.0; 3], "60", "");
    sym.ranges = ["AA,QJs", "QQ,JTs", "77,A9s"].map(String::from);
    sym.tree.sizing[1..].fill_with(Default::default);
    let mut s = open(&sym, "c");
    assert!(s.spot.suit_perms.len() > 1, "flop must have suit symmetry");
    for _ in 0..4 {
        s.iterate();
    }

    let walk_checks = |tree: &MwTree, mut idx: u32| -> u32 {
        for _ in 0..3 {
            let node = &tree.nodes[idx as usize];
            assert_eq!(node.kind, KIND_ACTION);
            idx = tree.child(node, 0);
        }
        idx
    };

    let chance_idx = walk_checks(&s.spot.tree, 0);
    let chance = &s.spot.tree.nodes[chance_idx as usize];
    assert_eq!(chance.kind, KIND_CHANCE);
    let perms = s.spot.perms_fixing(&[]);

    struct TwinSnap {
        turn: u8,
        card: u8,
        rep: u8,
        swap: usize,
        child: u32,
        rep_child: u32,
        before: Vec<f32>,
    }

    // Snapshot twin turn strategies and one fixed-turn twin river BEFORE
    // `ensure_symmetric()`, where untouched twins still fall back to uniform.
    let mut turn_twins_before: Vec<TwinSnap> = Vec::new();
    let mut fixed_turn_river_twins_before: Vec<TwinSnap> = Vec::new();
    for c in 0..52u8 {
        let child = s.spot.tree.children[chance.children_start as usize + c as usize];
        if child == SENTINEL {
            continue;
        }
        let (rep, swap) = s.spot.card_rep(c, &perms);
        if c != rep {
            let rep_child = s.spot.tree.children[chance.children_start as usize + rep as usize];
            turn_twins_before.push(TwinSnap {
                turn: c,
                card: c,
                rep,
                swap,
                child,
                rep_child,
                before: s.average_strategy(child),
            });
        } else if fixed_turn_river_twins_before.is_empty() {
            let r_perms = s.spot.perms_fixing(&[c]);
            if r_perms.len() > 1 {
                let r_chance_idx = walk_checks(&s.spot.tree, child);
                let r_chance = &s.spot.tree.nodes[r_chance_idx as usize];
                assert_eq!(r_chance.kind, KIND_CHANCE);
                for r in 0..52u8 {
                    let rc = s.spot.tree.children[r_chance.children_start as usize + r as usize];
                    if rc == SENTINEL {
                        continue;
                    }
                    let (r_rep, r_swap) = s.spot.card_rep(r, &r_perms);
                    if r != r_rep {
                        let r_rep_child =
                            s.spot.tree.children[r_chance.children_start as usize + r_rep as usize];
                        fixed_turn_river_twins_before.push(TwinSnap {
                            turn: c,
                            card: r,
                            rep: r_rep,
                            swap: r_swap,
                            child: rc,
                            rep_child: r_rep_child,
                            before: s.average_strategy(rc),
                        });
                    }
                }
            }
        }
    }
    assert!(
        !turn_twins_before.is_empty(),
        "expected suit-twin turn cards"
    );
    assert!(
        !fixed_turn_river_twins_before.is_empty(),
        "expected suit-twin river cards under a suit-fixing representative turn"
    );

    s.ensure_symmetric();

    let mut turn_nonuniform = 0usize;
    let mut turn_nontrivial_perm = 0usize;
    let mut turn_changed_by_copy = 0usize;
    let mut nested_river_checked = 0usize;
    let mut nested_river_nonuniform = 0usize;
    let mut nested_river_nontrivial_perm = 0usize;

    for snap in &turn_twins_before {
        let (c, rep, swap, child, rep_child, before) = (
            snap.card,
            snap.rep,
            snap.swap,
            snap.child,
            snap.rep_child,
            &snap.before,
        );
        let rep_node = &s.spot.tree.nodes[rep_child as usize];
        assert_eq!(rep_node.kind, KIND_ACTION);
        let p = rep_node.player as usize;
        let nh = s.spot.hands[p].len();
        let na = rep_node.num_children as usize;
        assert!(
            na >= 2,
            "turn node must have >= 2 actions to avoid uniform fallback"
        );
        let rep_strat = s.average_strategy(rep_child);
        let twin_strat = s.average_strategy(child);
        let tbl = &s.spot.hand_perm[p][swap];
        if twin_strat != *before {
            turn_changed_by_copy += 1;
        }
        let uniform = 1.0 / na as f32;
        if rep_strat.iter().any(|&v| (v - uniform).abs() > 1e-4) {
            turn_nonuniform += 1;
        }
        for a in 0..na {
            for i in 0..nh {
                let j = tbl[i] as usize;
                if j != i && rep_strat[a * nh + i].to_bits() != rep_strat[a * nh + j].to_bits() {
                    turn_nontrivial_perm += 1;
                }
                assert_eq!(
                    twin_strat[a * nh + i].to_bits(),
                    rep_strat[a * nh + j].to_bits(),
                    "flop twin turn {c} != permuted rep {rep} at action {a} hand {i}"
                );
            }
        }

        // Check nested river descendants copied under this twin turn card.
        let twin_r_chance_idx = walk_checks(&s.spot.tree, child);
        let rep_r_chance_idx = walk_checks(&s.spot.tree, rep_child);
        let twin_r_chance = &s.spot.tree.nodes[twin_r_chance_idx as usize];
        let rep_r_chance = &s.spot.tree.nodes[rep_r_chance_idx as usize];
        assert_eq!(twin_r_chance.kind, KIND_CHANCE);
        assert_eq!(rep_r_chance.kind, KIND_CHANCE);
        let suit_perm = &s.spot.suit_perms[swap];
        for r in 0..52u8 {
            let twin_r = s.spot.tree.children[twin_r_chance.children_start as usize + r as usize];
            if twin_r == SENTINEL {
                continue;
            }
            let r_mapped = permute_card(r, suit_perm);
            let rep_r =
                s.spot.tree.children[rep_r_chance.children_start as usize + r_mapped as usize];
            let rep_r_node = &s.spot.tree.nodes[rep_r as usize];
            assert_eq!(rep_r_node.kind, KIND_ACTION);
            let rp = rep_r_node.player as usize;
            let rnh = s.spot.hands[rp].len();
            let rna = rep_r_node.num_children as usize;
            assert!(rna >= 2, "nested river node must have >= 2 actions");
            let rep_r_strat = s.average_strategy(rep_r);
            let twin_r_strat = s.average_strategy(twin_r);
            let rtbl = &s.spot.hand_perm[rp][swap];
            let runiform = 1.0 / rna as f32;
            if rep_r_strat.iter().any(|&v| (v - runiform).abs() > 1e-4) {
                nested_river_nonuniform += 1;
            }
            for a in 0..rna {
                for i in 0..rnh {
                    let j = rtbl[i] as usize;
                    if j != i
                        && rep_r_strat[a * rnh + i].to_bits() != rep_r_strat[a * rnh + j].to_bits()
                    {
                        nested_river_nontrivial_perm += 1;
                    }
                    assert_eq!(
                        twin_r_strat[a * rnh + i].to_bits(),
                        rep_r_strat[a * rnh + j].to_bits(),
                        "nested river {r} under twin turn {c} != mapped river {r_mapped} under rep {rep}"
                    );
                }
            }
            nested_river_checked += 1;
        }
    }
    assert!(
        turn_changed_by_copy > 0,
        "ensure_symmetric must populate untouched turn twins"
    );
    assert!(turn_nonuniform > 0, "expected non-uniform turn strategies");
    assert!(
        turn_nontrivial_perm > 0,
        "expected nontrivial hand permutation on turn twins"
    );
    assert!(
        nested_river_checked > 0,
        "expected nested rivers under twin turns"
    );
    assert!(
        nested_river_nonuniform > 0,
        "expected non-uniform nested river strategies"
    );
    assert!(
        nested_river_nontrivial_perm > 0,
        "expected nontrivial hand permutation on nested rivers"
    );

    // Check twin river cards under a suit-fixing representative turn card.
    let mut fixed_river_changed = 0usize;
    let mut fixed_river_nonuniform = 0usize;
    let mut fixed_river_nontrivial_perm = 0usize;
    for snap in &fixed_turn_river_twins_before {
        let (t, r, r_rep, r_swap, rc, r_rep_child, before) = (
            snap.turn,
            snap.card,
            snap.rep,
            snap.swap,
            snap.child,
            snap.rep_child,
            &snap.before,
        );
        let rep_node = &s.spot.tree.nodes[r_rep_child as usize];
        assert_eq!(rep_node.kind, KIND_ACTION);
        let p = rep_node.player as usize;
        let nh = s.spot.hands[p].len();
        let na = rep_node.num_children as usize;
        assert!(
            na >= 2,
            "river node under fixed turn must have >= 2 actions"
        );
        let rep_strat = s.average_strategy(r_rep_child);
        let twin_strat = s.average_strategy(rc);
        let tbl = &s.spot.hand_perm[p][r_swap];
        if twin_strat != *before {
            fixed_river_changed += 1;
        }
        let uniform = 1.0 / na as f32;
        if rep_strat.iter().any(|&v| (v - uniform).abs() > 1e-4) {
            fixed_river_nonuniform += 1;
        }
        for a in 0..na {
            for i in 0..nh {
                let j = tbl[i] as usize;
                if j != i && rep_strat[a * nh + i].to_bits() != rep_strat[a * nh + j].to_bits() {
                    fixed_river_nontrivial_perm += 1;
                }
                assert_eq!(
                    twin_strat[a * nh + i].to_bits(),
                    rep_strat[a * nh + j].to_bits(),
                    "river twin {r} under rep turn {t} != permuted rep {r_rep} at action {a} hand {i}"
                );
            }
        }
    }
    assert!(
        fixed_river_changed > 0,
        "ensure_symmetric must populate untouched twin rivers under representative turn"
    );
    assert!(
        fixed_river_nonuniform > 0,
        "expected non-uniform river strategies"
    );
    assert!(
        fixed_river_nontrivial_perm > 0,
        "expected nontrivial hand permutation on twin rivers"
    );

    check(sym, "c", 2);
}
