//! The kernels of the blockers (preflop/gpu/removal.cu) against the plain ones
//! they were made from, bit by bit, and timings of whole Preflop Lab solves.
//!
//!     cargo test --release -p solver --features gpu --test preflop_removal_perf -- --test-threads=1
//!
//! The timings are manual. Build this test on both revisions and alternate
//! fresh processes; each prints one RESULT line of JSON:
//!
//!     RP_CASE=site RP_ROUNDS=300 cargo test ... -- --ignored --nocapture solve_on_the_card
//!
//! RP_DUMP names a file for all the numbers of a run (little-endian f32), to
//! compare two revisions number by number and not only by their fingerprints.

/// Made-up numbers, the same in every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 8
    }
    fn below(&mut self, n: usize) -> usize {
        (self.roll() % n as u64) as usize
    }
    /// From 0 up to 1.
    fn part(&mut self) -> f32 {
        self.below(1 << 24) as f32 / (1 << 24) as f32
    }
}

/// `pf_removal_over` in removal.cu: x / by, where 1 / by is known already.
fn over(x: f32, by: f32) -> f32 {
    let per = 1.0 / by;
    let q = x * per;
    (-by).mul_add(q, x).mul_add(per, q)
}

/// The kernels divide this way and must get what a division gives, to the bit.
#[test]
fn dividing_by_a_known_inverse_is_exact() {
    let check = |x: f32, by: f32| {
        assert_eq!(over(x, by).to_bits(), (x / by).to_bits(), "{x:e} / {by:e}");
    };
    // A reach by the combos of its class. The smallest can come out one float
    // off, but the kernels divide this way only at a mass of 1e-12 and more, and
    // add it to what the hero's two cards leave of that: at least the half.
    let (end, one, left) = (4.8e-38f32.to_bits(), 1f32.to_bits(), 0.5e-12f32);
    for by in [4.0, 6.0, 12.0] {
        for small in (0..end).step_by(97).map(f32::from_bits) {
            assert_eq!(left + over(small, by), left + small / by);
        }
        check(0.0, by);
        (end..=one)
            .step_by(997)
            .for_each(|x| check(f32::from_bits(x), by));
    }
    // by any mass, for quotients from 2 down to 1e-17
    let mut dice = Dice(3);
    for _ in 0..1_000_000 {
        let by = (1.0 + dice.part()) * 0.5f32.powi(1 + dice.below(39) as i32);
        let quotient = (1.0 + dice.part()) * 0.1f32.powi(dice.below(18) as i32);
        check(by * quotient, by);
    }
    // Only a quotient next to the middle of two floats could be rounded the
    // wrong way. So take whole numbers of 24 bits for the divisor and find the x
    // that lead there: 2^m x = by * middle - rest.
    let mut middles = 0;
    for by in (1i64 << 23 | 1..1 << 24).step_by(2 * 211) {
        let mut inverse = by; // of `by`, modulo 2^64: each step doubles its right bits
        for _ in 0..5 {
            inverse = inverse.wrapping_mul(2i64.wrapping_sub(by.wrapping_mul(inverse)));
        }
        for (m, top) in [(25, 0), (24, 1 << 24)] {
            for rest in (-15i64..=15).step_by(2) {
                let middle = rest.wrapping_mul(inverse) & ((1 << m) - 1) | top;
                let x = (by * middle - rest) >> m;
                if middle >= 1 << 24 && (1 << 23..1 << 24).contains(&x) {
                    // the size of a mass: from 1e-12 to 1
                    let size = 0.5f32.powi(24 + (by / 422 % 39) as i32);
                    check(x as f32 * size, by as f32 * size);
                    middles += 1;
                }
            }
        }
    }
    assert!(middles > 150_000, "{middles}");
}

#[cfg(feature = "card")]
mod card {
    use std::{env, sync::Arc, time::Instant};

    use super::Dice;
    use serde_json::json;
    use solver::{
        device::{
            driver::{CudaContext, CudaFunction, CudaStream, LaunchConfig, PushKernelArg},
            nvrtc::{compile_ptx_with_opts, CompileOptions},
        },
        preflop::{
            equity::{class_prob, EquityTable, NUM_CLASSES as NC},
            gpu::{PreflopGpu, LEARN_SAMPLES, LEARN_SEED},
            removal::weights,
            PreflopConfig, PreflopSolver,
        },
    };

    /// The kernels as they were first written: a block for each terminal, and
    /// every number read and divided where it is used.
    const PLAIN: &str = r#"
typedef unsigned int u32;
#define NC 169
#define NR 13
#define DECK_SCALE (1326.0f / 1225.0f)

extern "C" __global__ void pf_removal_rank_mass(
    const float* __restrict__ reach, u32 blocks, float* rank_mass)
{
    __shared__ float rs[4][NC];
    u32 warp = threadIdx.x >> 5;
    u32 lane = threadIdx.x & 31;
    u32 b = blockIdx.x * 4 + warp;
    if (b >= blocks) return;
    const float* r = reach + (size_t)b * NC;
    for (int j = lane; j < NC; j += 32) rs[warp][j] = r[j];
    __syncwarp();
    if (lane < NR) {
        int rank = (int)lane;
        float sum = 0.f;
        for (int a = 0; a < NR; a++) {
            if (a == rank) {
                for (int c = 0; c < NR; c++) {
                    float x = rs[warp][a * NR + c];
                    sum += (c == rank ? 0.5f : 0.25f) * x;
                }
            } else {
                sum += 0.25f * rs[warp][a * NR + rank];
            }
        }
        rank_mass[(size_t)b * NR + rank] = sum;
    }
}

__device__ __forceinline__ float pf_removal_mass(
    const float* __restrict__ reach, const float* __restrict__ reach_mass,
    const float* __restrict__ rank_mass, u32 block, int h)
{
    int a = h / 13, c = h % 13;
    float combos = a == c ? 6.f : (a > c ? 4.f : 12.f);
    const float* m = rank_mass + (size_t)block * NR;
    float compatible = reach_mass[block] - m[a] - m[c] + reach[(size_t)block * NC + h] / combos;
    return fmaxf(0.f, DECK_SCALE * compatible);
}

extern "C" __global__ void pf_removal_heads_up(
    const u32* __restrict__ terms, int count, int p, int np,
    const int* __restrict__ live_arr, const float* __restrict__ pots,
    const float* __restrict__ inv, const float* __restrict__ rw,
    const float* __restrict__ potg, const int* __restrict__ calib,
    const float* __restrict__ cbase, float clip_lo, float clip_hi,
    const float* __restrict__ eqw,
    const u32* __restrict__ reach_src, const float* __restrict__ reach,
    const float* __restrict__ reach_mass, const float* __restrict__ rank_mass,
    const u32* __restrict__ eq_slots, const float* __restrict__ eq_cache,
    int use_eq_cache, unsigned long long eq_cache_stride,
    const u32* __restrict__ val_slot, float* val)
{
    if (blockIdx.x >= (u32)count) return;
    u32 nd = terms[blockIdx.x];
    int lv = live_arr[nd];
    if (!((lv >> p) & 1)) return;
    float prob = 1.f;
    u32 block = 0;
    for (int q = 0; q < np; q++) {
        if (q == p) continue;
        u32 b = reach_src[(size_t)nd * np + q];
        prob *= reach_mass[b];
        if ((lv >> q) & 1) block = b;
    }
    float mass = reach_mass[block];
    float invp = inv[(size_t)nd * np + p];
    float w = rw[(size_t)nd * np + p];
    int mode = calib[nd];
    int channel = w < 1.f ? 1 : 2;
    const float* rq = reach + (size_t)block * NC;
    for (int h = threadIdx.x; h < NC; h += blockDim.x) {
        float v = 0.f;
        float cond = pf_removal_mass(reach, reach_mass, rank_mass, block, h);
        if (prob > 0.f && cond > 0.f) {
            float equity, relative = 0.f;
            if (use_eq_cache) {
                equity = eq_cache[(size_t)eq_slots[block] * NC + h] * mass;
                if (mode == 2)
                    relative = eq_cache[(size_t)channel * eq_cache_stride + (size_t)eq_slots[block] * NC + h] * mass;
            } else {
                float d = 0.f;
                for (int j = 0; j < NC; j++) d += eqw[(u32)j * NC + h] * rq[j];
                equity = d;
                if (mode == 2) {
                    const float* table = eqw + channel * NC * NC;
                    float e = 0.f;
                    for (int j = 0; j < NC; j++) e += table[j * NC + h] * rq[j];
                    relative = e;
                }
            }
            equity /= cond;
            float share;
            if (mode == 2) {
                relative /= cond;
                float blend = fminf(fabsf(w - 1.f) / 0.08f, 1.f);
                share = pots[nd] * (equity + blend * (relative - equity));
            } else if (mode) {
                float r = cbase[h] * w;
                r = r < clip_lo ? clip_lo : (r > clip_hi ? clip_hi : r);
                share = potg[nd] * equity * r;
            } else {
                float pe = pots[nd];
                share = pe * equity * w;
                if (share > pe) share = pe;
            }
            v = prob * (share - invp);
        }
        val[(size_t)val_slot[nd] * NC + h] = v;
    }
}

extern "C" __global__ void pf_removal_scale(
    const u32* __restrict__ terms, int count, int p, int np,
    const u32* __restrict__ reach_src, const float* __restrict__ reach,
    const float* __restrict__ reach_mass, const float* __restrict__ rank_mass,
    const u32* __restrict__ val_slot, float* val)
{
    if (blockIdx.x >= (u32)count) return;
    u32 nd = terms[blockIdx.x];
    for (int h = threadIdx.x; h < NC; h += blockDim.x) {
        float scale = 1.f;
        for (int q = 0; q < np; q++) {
            if (q == p) continue;
            u32 block = reach_src[(size_t)nd * np + q];
            float mass = reach_mass[block];
            scale *= mass > 0.f ? pf_removal_mass(reach, reach_mass, rank_mass, block, h) / mass : 0.f;
        }
        val[(size_t)val_slot[nd] * NC + h] *= scale;
    }
}
"#;

    fn equity() -> Arc<EquityTable> {
        Arc::new(EquityTable::load_or_build_exact(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../cache/preflop_eq169_exact.bin"
        )))
    }

    /// Games as the Preflop Lab builds them, with the nets a new game gets.
    fn game(case: &str) -> PreflopConfig {
        let mut cfg = match case {
            // heads-up for cash, many flops with chips behind
            "hu" => json!({
                "positions": ["SB", "BB"], "stack": 100.0, "posts": [0.5, 1.0], "limp": true,
                "open_raises": [2.0, 2.5, 3.0], "raise_mults": [3.0, 4.0], "max_raises": 4,
                "add_allin": true, "rake_pct": 5.0, "rake_cap": 3.0,
            }),
            "three" => json!({
                "positions": ["BTN", "SB", "BB"], "stack": 40.0, "posts": [0.0, 0.5, 1.0],
                "limp": true, "open_raises": [2.0, 2.5], "raise_mults": [3.0], "max_raises": 3,
                "add_allin": true, "rake_pct": 5.0, "rake_cap": 3.0, "leaf_net_3p": "v1",
            }),
            // six at an online table: one open size, no limps
            "site" => json!({
                "positions": ["UTG", "HJ", "CO", "BTN", "SB", "BB"], "stack": 100.0,
                "posts": [0.0, 0.0, 0.0, 0.0, 0.5, 1.0], "limp": false, "open_raises": [2.0],
                "raise_mults": [3.0], "raise_mults_oop": [4.0], "fourbet_mults": [2.3],
                "fourbet_mults_oop": [2.7], "max_raises": 4, "add_allin": true,
                "caller_extra": 1.0, "rake_pct": 5.0, "rake_cap": 3.0, "leaf_net_3p": "v1",
            }),
            // six with limps
            "limps" => json!({
                "positions": ["UTG", "HJ", "CO", "BTN", "SB", "BB"], "stack": 100.0,
                "posts": [0.0, 0.0, 0.0, 0.0, 0.5, 1.0], "limp": true, "open_raises": [2.5, 4.0],
                "raise_mults": [3.0], "raise_mults_oop": [4.0], "fourbet_mults": [2.3],
                "fourbet_mults_oop": [2.7], "max_raises": 3, "limper_extra": 1.0,
                "caller_extra": 1.0, "rake_pct": 5.0, "rake_cap": 3.0, "leaf_net_3p": "v1",
            }),
            // a final table of eight with bounties
            "final" => json!({
                "positions": ["UTG", "UTG1", "LJ", "HJ", "CO", "BTN", "SB", "BB"], "stack": 20.0,
                "posts": [0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.5, 1.0], "ante": 0.125, "limp": false,
                "open_raises": [2.0], "raise_mults": [3.0], "max_raises": 2, "add_allin": true,
                "leaf_net_icm": "v1",
                "icm": {"payouts": [30.0, 20.0, 14.0, 10.5, 8.0, 6.5, 5.5, 5.5],
                        "bounties": {"seats": [5.0, 2.0, 6.0, 8.0, 2.0, 4.0, 7.0, 3.0],
                                     "elsewhere": 0.0, "paid": 0.5}},
            }),
            _ => panic!("unknown RP_CASE {case}"),
        };
        cfg["allin_threshold"] = json!(0.300000001);
        cfg["card_removal"] = json!(true);
        cfg["realization"] = json!("leafnet");
        cfg["leaf_net"] = json!("v4");
        serde_json::from_value(cfg).unwrap()
    }

    /// What the kernels read of a game: its terminals, and the seats' ranges.
    #[derive(Default)]
    struct Game {
        seats: usize,
        live: Vec<i32>,
        pot: Vec<f32>,
        /// Per terminal and seat: the chips it put in, how well it plays its
        /// hands, and its range there (a block of `reach`).
        paid: Vec<f32>,
        plays: Vec<f32>,
        range: Vec<u32>,
        /// Heads-up terminals with one pot.
        heads: Vec<u32>,
        /// 169 to a range.
        reach: Vec<f32>,
    }

    impl Game {
        /// A real game's terminals. The ranges come from made-up strategies:
        /// every second hand plays one action always, the others mix, and at one
        /// node in eight there is an action that nobody takes.
        fn real(case: &str, dice: &mut Dice) -> Game {
            let s = PreflopSolver::new(game(case), equity()).unwrap();
            let mut g = Game {
                seats: s.n,
                ..Game::default()
            };
            for _ in 0..s.n {
                g.reach.extend((0..NC).map(class_prob));
            }
            let mut at: Vec<u32> = (0..s.n as u32).collect();
            g.walk(&s, 0, &mut at, dice);
            g
        }

        fn walk(&mut self, s: &PreflopSolver, node: usize, at: &mut [u32], dice: &mut Dice) {
            let nd = &s.nodes[node];
            let actions = nd.actions.len();
            if actions == 0 {
                self.terminal(nd.live, nd.pot as f32, &nd.invested, at, dice);
                if nd.live.count_ones() == 2 && !nd.side_pots.is_empty() {
                    self.heads.pop();
                }
                return;
            }
            let (seat, never) = (nd.actor as usize, dice.below(8 * actions));
            let (before, first) = (at[seat] as usize, self.reach.len() / NC);
            self.reach.resize((first + actions) * NC, 0.0);
            for h in 0..NC {
                let mut plays = vec![0f32; actions];
                if dice.below(2) == 0 {
                    plays[dice.below(actions)] = 1.0;
                } else {
                    plays.fill_with(|| dice.part());
                }
                if never < actions {
                    plays[never] = 0.0;
                }
                let sum: f32 = plays.iter().sum();
                for (a, part) in plays.iter().enumerate() {
                    self.reach[(first + a) * NC + h] =
                        self.reach[before * NC + h] * if sum > 0.0 { part / sum } else { 0.0 };
                }
            }
            for a in 0..actions {
                at[seat] = (first + a) as u32;
                self.walk(s, s.child(node, a), at, dice);
            }
            at[seat] = before as u32;
        }

        fn terminal(&mut self, live: u32, pot: f32, paid: &[f64], at: &[u32], dice: &mut Dice) {
            if live.count_ones() == 2 {
                self.heads.push(self.live.len() as u32);
            }
            self.live.push(live as i32);
            self.pot.push(pot);
            self.paid.extend(paid.iter().map(|&x| x as f32));
            self.range.extend(at);
            for _ in at {
                self.plays.push(if dice.below(8) == 0 {
                    1.0
                } else {
                    0.89 + 0.22 * dice.part()
                });
            }
        }

        /// `count` terminals over ranges no game has so many of (`hard_ranges`).
        fn hard(seats: usize, count: usize, reach: &[f32], dice: &mut Dice) -> Game {
            let mut g = Game {
                seats,
                reach: reach.to_vec(),
                ..Game::default()
            };
            let mut at = vec![0u32; seats];
            for i in 0..count {
                for range in &mut at {
                    if i == 0 || dice.below(3) == 0 {
                        let kind = match dice.below(40) {
                            0 => 0,
                            k @ 1..=6 => k,
                            _ => 7,
                        };
                        *range = (kind + KINDS * dice.below(reach.len() / NC / KINDS)) as u32;
                    }
                }
                // two seats stay in, or any number of them
                let (one, all) = (dice.below(seats), (1u32 << seats) - 1);
                let two = 1 << one | 1 << ((one + 1 + dice.below(seats - 1)) % seats);
                let any = (1 + dice.below(all as usize)) as u32;
                let live = if dice.below(2) == 0 { two } else { any };
                let paid: Vec<f64> = (0..seats).map(|_| (dice.below(5) * 3) as f64).collect();
                g.terminal(live, 1.0 + 60.0 * dice.part(), &paid, &at, dice);
            }
            g
        }

        /// What the ordinary kernels leave for seat p: the chance that all the
        /// others get there, times what it wins or has paid. So 0 where one of
        /// them never does, which the kernels here count on.
        fn values(&self, p: usize, mass: &[f32], dice: &mut Dice) -> Vec<f32> {
            let mut values = Vec::with_capacity(self.live.len() * NC);
            for (i, live) in self.live.iter().enumerate() {
                let at = &self.range[i * self.seats..][..self.seats];
                let others = (0..self.seats).filter(|&q| q != p);
                let chance: f32 = others.map(|q| mass[at[q] as usize]).product();
                values.extend((0..NC).map(|_| {
                    if chance <= 0.0 {
                        0.0
                    } else if live >> p & 1 == 0 {
                        chance * -self.paid[i * self.seats + p]
                    } else if dice.below(16) == 0 {
                        0.0
                    } else {
                        chance * (40.0 * dice.part() - 10.0)
                    }
                }));
            }
            values
        }
    }

    const KINDS: usize = 8;

    /// Ranges of eight kinds in turn: nobody; one class; a class next to
    /// nothing; hands of every size down to the smallest floats; a mass around
    /// the 1e-12 where the kernels start to divide plainly; a range of any
    /// size; two classes; an ordinary range.
    fn hard_ranges(dice: &mut Dice) -> Vec<f32> {
        let mut reach = Vec::new();
        for i in 0..KINDS * 2 * NC {
            let (kind, nth) = (i % KINDS, i / KINDS);
            let small = |k: usize| 10f64.powi(-(k as i32 % 46)) as f32;
            let mut range: Vec<f32> = (0..NC)
                .map(|h| match dice.below(5) {
                    0 | 1 => 0.0,
                    _ => class_prob(h) * dice.part(),
                })
                .collect();
            match kind {
                0 => range.fill(0.0),
                1 | 2 | 6 => {
                    let (one, two) = (nth % NC, dice.below(NC));
                    let own = class_prob(one) * if kind == 2 { small(nth) } else { 1.0 };
                    range.fill(0.0);
                    if kind == 6 {
                        range[two] = class_prob(two) * small(nth);
                    }
                    range[one] = own;
                }
                3 => range.iter_mut().for_each(|x| *x *= small(dice.below(46))),
                4 => {
                    let to = 1e-12 * (0.5 + dice.part()) / range.iter().sum::<f32>();
                    range.iter_mut().for_each(|x| *x *= to);
                }
                5 => range.iter_mut().for_each(|x| *x *= small(nth)),
                _ => {}
            }
            reach.extend(range);
        }
        reach
    }

    struct Kernels {
        rank_mass: CudaFunction,
        heads_up: CudaFunction,
        scale: CudaFunction,
    }

    struct Card {
        stream: Arc<CudaStream>,
        plain: Kernels,
        app: Kernels,
        /// The equity tables times the blockers' weights, and a cache of what
        /// the heads-up kernel would sum up from them (any numbers will do).
        tables: Vec<f32>,
        cache: Vec<f32>,
    }

    const CACHED: usize = 1000;

    impl Card {
        fn new() -> Card {
            solver::gpu::ensure_cuda().unwrap();
            let ctx = CudaContext::new(0).unwrap();
            let (major, minor) = ctx.compute_capability().unwrap();
            let arch: &'static str = format!("compute_{major}{minor}").leak();
            let load = |text: &str| {
                let options = CompileOptions {
                    arch: Some(arch),
                    ..Default::default()
                };
                let module = ctx
                    .load_module(compile_ptx_with_opts(text, options).unwrap())
                    .unwrap();
                let kernel = |name: &str| module.load_function(name).unwrap();
                Kernels {
                    rank_mass: kernel("pf_removal_rank_mass"),
                    heads_up: kernel("pf_removal_heads_up"),
                    scale: kernel("pf_removal_scale"),
                }
            };
            let (eq, w) = (equity(), weights());
            let mut tables = Vec::new();
            for played in [1.0, 0.9, 1.1] {
                for j in 0..NC {
                    tables.extend((0..NC).map(|h| eq.eq(h, j) * played * w[h * NC + j]));
                }
            }
            let mut dice = Dice(0x9e3779b97f4a7c15);
            Card {
                stream: ctx.new_stream().unwrap(),
                plain: load(PLAIN),
                app: load(include_str!("../src/preflop/gpu/removal.cu")),
                tables,
                cache: (0..3 * CACHED * NC).map(|_| dice.part()).collect(),
            }
        }

        /// The three kernels one after the other, launched as the app does it
        /// (gpu/removal.rs) for seat p: the rank masses, the values after the
        /// heads-up kernel, and the values after the last.
        fn run(
            &self,
            k: &Kernels,
            g: &Game,
            p: usize,
            cached: bool,
            values: &[f32],
        ) -> [Vec<f32>; 3] {
            let s = &self.stream;
            let (count, ranges) = (g.live.len(), g.reach.len() / NC);
            let floats = |v: &[f32]| s.clone_htod(v).unwrap();
            let numbers = |v: Vec<u32>| s.clone_htod(&v).unwrap();
            // The kernels find a terminal by its node, and its values by the
            // node's row: number the first backwards and shift the second.
            let node = |i: usize| count - 1 - i;
            let by_node = |of: &[f32], each: usize| -> Vec<f32> {
                let rows = of.chunks(each).rev();
                rows.flatten().copied().collect()
            };
            let terms = numbers((0..count).map(|i| node(i) as u32).collect());
            let heads = numbers(g.heads.iter().map(|&i| node(i as usize) as u32).collect());
            let live = s.clone_htod(&g.live.iter().rev().copied().collect::<Vec<i32>>());
            let modes: Vec<i32> = (0..count).map(|nd| (nd % 3) as i32).collect();
            let (live, modes) = (live.unwrap(), s.clone_htod(&modes).unwrap());
            let gross: Vec<f32> = g.pot.iter().rev().map(|x| 1.04 * x).collect();
            let (pot, gross) = (floats(&by_node(&g.pot, 1)), floats(&gross));
            let paid = floats(&by_node(&g.paid, g.seats));
            let plays = floats(&by_node(&g.plays, g.seats));
            let source = numbers(g.range.chunks(g.seats).rev().flatten().copied().collect());
            let row = |nd: usize| (nd + 5) % count;
            let rows = numbers((0..count).map(|nd| row(nd) as u32).collect());
            let mut val = vec![0f32; values.len()];
            for i in 0..count {
                val[row(node(i)) * NC..][..NC].copy_from_slice(&values[i * NC..][..NC]);
            }
            let mut val = floats(&val);
            let base: Vec<f32> = (0..NC).map(|h| 0.7 + 0.6 * h as f32 / NC as f32).collect();
            let (base, clip) = (floats(&base), (0.8f32, 1.15f32));
            let (reach, mass) = (floats(&g.reach), floats(&masses(&g.reach)));
            let (tables, cache) = (floats(&self.tables), floats(&self.cache));
            let slots = numbers((0..ranges).map(|b| (b * 7 % CACHED) as u32).collect());
            let mut rank = s.alloc_zeros::<f32>(ranges * 13).unwrap();
            let (p, np, cached) = (p as i32, g.seats as i32, cached as i32);
            let (blocks, all, hu) = (ranges as u32, count as i32, g.heads.len() as i32);
            let stride = (CACHED * NC) as u64;
            let launch = |grid: u32, threads: u32| LaunchConfig {
                grid_dim: (grid, 1, 1),
                block_dim: (threads, 1, 1),
                shared_mem_bytes: 0,
            };
            unsafe {
                s.launch_builder(&k.rank_mass)
                    .arg(&reach)
                    .arg(&blocks)
                    .arg(&mut rank)
                    .launch(launch(blocks.div_ceil(4), 128))
                    .unwrap();
                s.launch_builder(&k.heads_up)
                    .arg(&heads)
                    .arg(&hu)
                    .arg(&p)
                    .arg(&np)
                    .arg(&live)
                    .arg(&pot)
                    .arg(&paid)
                    .arg(&plays)
                    .arg(&gross)
                    .arg(&modes)
                    .arg(&base)
                    .arg(&clip.0)
                    .arg(&clip.1)
                    .arg(&tables)
                    .arg(&source)
                    .arg(&reach)
                    .arg(&mass)
                    .arg(&rank)
                    .arg(&slots)
                    .arg(&cache)
                    .arg(&cached)
                    .arg(&stride)
                    .arg(&rows)
                    .arg(&mut val)
                    .launch(launch(hu as u32, 192))
                    .unwrap();
            }
            let repriced = s.clone_dtoh(&val).unwrap();
            unsafe {
                s.launch_builder(&k.scale)
                    .arg(&terms)
                    .arg(&all)
                    .arg(&p)
                    .arg(&np)
                    .arg(&source)
                    .arg(&reach)
                    .arg(&mass)
                    .arg(&rank)
                    .arg(&rows)
                    .arg(&mut val)
                    .launch(launch(all as u32, 192))
                    .unwrap();
            }
            [
                s.clone_dtoh(&rank).unwrap(),
                repriced,
                s.clone_dtoh(&val).unwrap(),
            ]
        }

        /// Both sets of kernels over the same numbers for seat p.
        fn compare(&self, g: &Game, p: usize, dice: &mut Dice, apart: &mut Apart) {
            let values = g.values(p, &masses(&g.reach), dice);
            for cached in [true, false] {
                let plain = self.run(&self.plain, g, p, cached, &values);
                let app = self.run(&self.app, g, p, cached, &values);
                for (stage, (plain, app)) in plain.iter().zip(&app).enumerate() {
                    apart.count(stage, plain, app);
                }
            }
        }
    }

    fn masses(reach: &[f32]) -> Vec<f32> {
        reach.chunks(NC).map(|r| r.iter().sum()).collect()
    }

    /// How far apart the two sets of kernels are, after each of the three.
    #[derive(Default)]
    struct Apart {
        numbers: [usize; 3],
        zeros: [usize; 3],
        differ: [usize; 3],
        most: [f32; 3],
    }

    impl Apart {
        fn count(&mut self, stage: usize, plain: &[f32], app: &[f32]) {
            assert_eq!(plain.len(), app.len());
            self.numbers[stage] += plain.len();
            for (x, y) in plain.iter().zip(app) {
                assert!(x.is_finite());
                self.zeros[stage] += (*x == 0.0) as usize;
                if x.to_bits() != y.to_bits() {
                    self.differ[stage] += 1;
                    self.most[stage] = self.most[stage].max((x - y).abs());
                }
            }
        }

        fn done(&self, name: &str) {
            println!(
                "{name}: rank masses, heads-up, all: {:?} numbers, {:?} of them 0; {:?} differ, by {:?} at most",
                self.numbers, self.zeros, self.differ, self.most
            );
            assert_eq!(self.differ, [0; 3], "{name}");
            assert!(
                (0..3).all(|k| self.zeros[k] < self.numbers[k] * 4 / 5),
                "{name}"
            );
        }
    }

    /// The trees of real games, for every seat, with the equity cache and
    /// without it: what the plain kernels write, to the bit.
    #[test]
    fn games_get_the_same_bits_as_from_the_plain_kernels() {
        let (card, mut dice) = (Card::new(), Dice(1));
        for case in ["hu", "three", "site", "limps", "final"] {
            let g = Game::real(case, &mut dice);
            let mut apart = Apart::default();
            for p in 0..g.seats {
                card.compare(&g, p, &mut dice, &mut apart);
            }
            apart.done(&format!(
                "{case}, {} seats, {} terminals, {} of them heads-up",
                g.seats,
                g.live.len(),
                g.heads.len()
            ));
        }
    }

    /// Two to nine seats, few terminals to many (a block of threads takes 1 to
    /// 12 of them, and the last one what is left), ranges that nobody has and
    /// masses down to the smallest floats.
    #[test]
    fn hard_numbers_get_the_same_bits_as_from_the_plain_kernels() {
        let (card, mut dice) = (Card::new(), Dice(2));
        let reach = hard_ranges(&mut dice);
        let counts = [
            1, 2, 700, 1023, 1024, 1025, 1537, 2100, 2600, 3200, 3700, 4200, 4700, 5200, 5700,
            6143, 6144, 6145, 8000, 9500, 11000, 13000,
        ];
        let mut apart = Apart::default();
        for (i, count) in counts.into_iter().enumerate() {
            for seats in [2 + i % 8, 2 + (i + 3) % 8] {
                let g = Game::hard(seats, count, &reach, &mut dice);
                if !g.heads.is_empty() {
                    card.compare(&g, dice.below(seats), &mut dice, &mut apart);
                }
            }
        }
        apart.done("2 to 9 seats");
    }

    fn number(name: &str, default: usize) -> usize {
        env::var(name).map_or(default, |v| v.parse().expect(name))
    }

    /// One number for a list of them, and the list itself where RP_DUMP says.
    fn keep(name: &str, values: &[f32]) -> String {
        if let Ok(path) = env::var("RP_DUMP") {
            let path = format!("{path}.{name}");
            assert!(!std::path::Path::new(&path).exists(), "{path} exists");
            let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
            std::fs::write(path, bytes).unwrap();
        }
        let hash = values.iter().fold(0xcbf29ce484222325u64, |hash, v| {
            (hash ^ v.to_bits() as u64).wrapping_mul(0x100000001b3)
        });
        format!("{hash:016x}")
    }

    /// A solve as the app runs it on the card, for a fixed number of rounds.
    #[test]
    #[ignore = "manual timing"]
    fn solve_on_the_card() {
        let case = env::var("RP_CASE").unwrap_or_else(|_| "site".into());
        let (rounds, every) = (number("RP_ROUNDS", 300), number("RP_CHECK", 100));
        let budget = number("RP_BUDGET_MB", 3500) as u64;
        let mut s = PreflopSolver::new(game(&case), equity()).unwrap();
        let (mut g, plan) = PreflopGpu::new_throughput(&s, budget).unwrap();
        if s.multiway_equity_model() == "coupled_deck_v1" && s.n > 2 {
            g.learn_on_samples(&s, LEARN_SAMPLES, LEARN_SEED).unwrap();
        }
        // the first rounds record the launches: outside the clock
        for _ in 0..3 {
            g.iterate(&mut s).unwrap();
        }
        g.gaps_and_evs().unwrap();
        g.gaps_and_evs().unwrap();
        let start = Instant::now();
        let (mut learning, mut refresh, mut checks) = (0.0, 0.0, 0.0);
        let mut last = (Vec::new(), Vec::new());
        for i in 1..=rounds {
            let t = Instant::now();
            g.iterate(&mut s).unwrap();
            learning += t.elapsed().as_secs_f64();
            let at = s.iteration;
            if i % 50 == 0 {
                let t = Instant::now();
                assert!(g.refresh_leaf_on_gpu(&mut s, at).unwrap());
                if g.has_leaf3() {
                    assert!(g.refresh_leaf3_on_gpu(&mut s, at).unwrap());
                }
                refresh += t.elapsed().as_secs_f64();
            }
            if i % every == 0 || i == rounds {
                let t = Instant::now();
                assert!(g.leaf_measure_begin_on_gpu(&mut s, at).unwrap());
                last = g.gaps_and_evs().unwrap();
                g.leaf_measure_end_on_gpu(&mut s).unwrap();
                checks += t.elapsed().as_secs_f64();
            }
        }
        let seconds = start.elapsed().as_secs_f64();
        g.sync_to_cpu(&mut s).unwrap();
        g.sync_leaf_corr_to_cpu(&mut s).unwrap();
        let (gaps, evs) = last;
        assert!(gaps.iter().chain(&evs).all(|v| v.is_finite()));
        let posted = s.cfg.posts.iter().sum::<f64>() + s.cfg.ante_total();
        let (regrets, sums) = s.arena_snapshot();
        let corrections = s.leaf_terminals().map_or(Vec::new(), |t| t.2.to_vec());
        let line = json!({
            "case": case, "plan": plan.mode, "static_cdf": plan.static_cdf, "rounds": rounds,
            "nodes": s.nodes.len(), "solve_s": seconds, "learning_s": learning,
            "refresh_s": refresh, "checks_s": checks,
            // what the seats could gain between them, as a share of the money posted
            "exploit_pct": 100.0 * gaps.iter().sum::<f64>() / posted, "gaps": gaps, "evs": evs,
            "hash": {"regrets": keep("regrets", &regrets), "sums": keep("sums", &sums),
                     "corrections": keep("corrections", &corrections)},
        });
        println!("RESULT {line}");
    }
}
