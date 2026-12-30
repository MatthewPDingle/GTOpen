//! Small saves (`pack.rs`) may get faster, but stay what they are: the files
//! and the solves that open from them are compared, to the last bit, with what
//! version 1.121.1 made of the same numbers.

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use solver::{
    multiway::{self, MwSolver, MwSpot, MwSpotConfig, MwTreeConfig, NP},
    query::PostflopStats,
    store::Store,
    tree::{parse_sizes, StreetSizing, TreeConfig, KIND_ACTION, NO_DATA},
    Solver, Spot, SpotConfig, Storage,
};

const BOTH: [Storage; 2] = [Storage::F32, Storage::Compressed];

/// Bets and raises for one street, in percent of the pot.
type Menu = (&'static str, &'static str);

fn sizing((bet, raise): Menu) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    }
}

/// The two engines.
enum Solve {
    Two(Solver),
    Three(MwSolver),
}

impl Solve {
    fn two(board: &str, ranges: [&str; 2], menus: [Menu; 3], storage: Storage) -> Solve {
        let tree = TreeConfig {
            starting_pot: 60.0,
            effective_stack: 200.0,
            oop: menus.map(sizing),
            ip: menus.map(sizing),
            ..Default::default()
        };
        let config = SpotConfig {
            board: board.into(),
            range_oop: ranges[0].into(),
            range_ip: ranges[1].into(),
            tree,
        };
        let spot = Arc::new(Spot::new(config).unwrap());
        Solve::Two(Solver::with_storage(spot, storage))
    }

    fn three(board: &str, ranges: [&str; NP], menus: [Menu; 3], storage: Storage) -> Solve {
        let mut tree = MwTreeConfig::uniform(10.0, 40.0, &[], &[]);
        tree.sizing = std::array::from_fn(|_| menus.map(sizing));
        let config = MwSpotConfig {
            board: board.into(),
            ranges: ranges.map(String::from),
            tree,
            seats: None,
        };
        Solve::Three(MwSolver::new(
            Arc::new(MwSpot::new(config).unwrap()),
            storage,
        ))
    }

    /// Regrets and strategy sums of each player.
    fn stores(&self) -> Vec<&Store> {
        match self {
            Solve::Two(s) => s.regrets.iter().chain(&s.strat).collect(),
            Solve::Three(s) => s.regrets.iter().chain(&s.strat).collect(),
        }
    }

    /// A small save of it, by way of the disk where there is no other.
    fn pack(&self) -> Vec<u8> {
        match self {
            Solve::Two(s) => {
                let path = temp("pack");
                s.save_small(path.to_str().unwrap(), None).unwrap();
                let file = std::fs::read(&path).unwrap();
                std::fs::remove_file(path).unwrap();
                file
            }
            Solve::Three(s) => {
                let mut file = Vec::new();
                multiway::save::save_small(s, None, &mut file).unwrap();
                file
            }
        }
    }

    fn unpack(&self, file: &[u8], storage: Storage) -> Solve {
        match self {
            Solve::Two(_) => {
                let path = temp("unpack");
                std::fs::write(&path, file).unwrap();
                let s = open(&path, 2, storage);
                std::fs::remove_file(path).unwrap();
                s
            }
            Solve::Three(_) => Solve::Three(multiway::save::load(file, storage).unwrap().0),
        }
    }
}

fn open(path: &Path, players: usize, storage: Storage) -> Solve {
    match players {
        2 => Solve::Two(Solver::load_with_storage(path.to_str().unwrap(), storage).unwrap()),
        _ => {
            let file = std::fs::File::open(path).unwrap();
            Solve::Three(multiway::save::load(file, storage).unwrap().0)
        }
    }
}

/// A new name for each call, as the tests run side by side.
fn temp(tag: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    static CALLS: AtomicU32 = AtomicU32::new(0);
    let (process, call) = (std::process::id(), CALLS.fetch_add(1, Relaxed));
    std::env::temp_dir().join(format!("gto_pack_perf_{process}_{call}_{tag}.gto"))
}

/// FNV-1a in 64 bits.
fn hash<B: std::borrow::Borrow<u8>>(bytes: impl IntoIterator<Item = B>) -> u64 {
    (bytes.into_iter()).fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ *b.borrow() as u64).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Everything behind the two lines a save begins with.
fn packed(file: &[u8]) -> &[u8] {
    file.splitn(3, |&b| b == b'\n').nth(2).unwrap()
}

/// Every number a solve holds.
fn state(s: &Solve) -> u64 {
    let floats = |v: &[f32]| hash(v.iter().flat_map(|x| x.to_bits().to_le_bytes()));
    let all = s.stores().into_iter().map(|store| match store {
        Store::F32(v) => floats(v.as_slice()),
        Store::I16 { q, scale } => {
            let q = q.as_slice().iter().flat_map(|x| x.to_le_bytes());
            hash(q) ^ floats(scale.as_slice()).rotate_left(1)
        }
        Store::U16 { q, scale } => {
            let q = q.as_slice().iter().flat_map(|x| x.to_le_bytes());
            hash(q) ^ floats(scale.as_slice()).rotate_left(1)
        }
    });
    hash(all.flat_map(u64::to_le_bytes))
}

// ---------------------------------------------------------------------------
// Made-up solves
// ---------------------------------------------------------------------------

/// The same numbers on every run and every computer.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, n: u32) -> u32 {
        self.0 = (self.0)
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) as u32) % n
    }

    /// One of 2 to the power of 0, -1, .. 1 - n.
    fn halved(&mut self, n: u32) -> f32 {
        1.0 / (1u32 << self.roll(n)) as f32
    }
}

/// Put `values` where decision `node` has its numbers.
fn put(store: &mut Store, node: usize, at: usize, values: &[f32]) {
    let most = values.iter().fold(0f32, |most, x| most.max(x.abs()));
    let part = |x: f32, all: f32| if most > 0.0 { x / most * all } else { 0.0 };
    match store {
        Store::F32(v) => v.as_mut_slice()[at..][..values.len()].copy_from_slice(values),
        Store::I16 { q, scale } => {
            scale.as_mut_slice()[node] = most;
            for (q, x) in q.as_mut_slice()[at..].iter_mut().zip(values) {
                *q = part(*x, 32767.0) as i16;
            }
        }
        Store::U16 { q, scale } => {
            scale.as_mut_slice()[node] = most;
            for (q, x) in q.as_mut_slice()[at..].iter_mut().zip(values) {
                *q = part(*x, 65535.0) as u16;
            }
        }
    }
}

/// Strategy sums and regrets of a decision, `na` actions x `nh` hands, with all
/// that a solve can have: hands play alike in runs, one action or several, evenly
/// or not, some of them hardly ever, and some hands never got there.
fn make_up(dice: &mut Dice, na: usize, nh: usize) -> [Vec<f32>; 2] {
    let (mut sums, mut regrets) = (vec![0f32; na * nh], vec![0f32; na * nh]);
    let size = 4096.0 * dice.halved(20);
    let mut own = vec![0f32; na];
    for h in 0..nh {
        if h == 0 || dice.roll(5) == 0 {
            let how = dice.roll(10);
            for x in &mut own {
                *x = match how {
                    0..=2 => 0.0,
                    3 | 4 => (dice.roll(4) * dice.roll(100)) as f32,
                    5 => 1.0,
                    6 => dice.halved(24),
                    7 => 1.0 + dice.roll(1 << 20) as f32,
                    8 => dice.roll(2) as f32,
                    _ => dice.roll(961) as f32,
                };
            }
            if how < 3 {
                own[dice.roll(na as u32) as usize] = 1.0;
            }
        }
        let weight = dice.halved(16) * (dice.roll(9) > 0) as u32 as f32;
        let behind = dice.roll(12) == 0;
        for a in 0..na {
            // hardly two hands are alike to the last bit
            let near = 1.0 + dice.roll(3) as f32 * dice.roll(1000) as f32 / 65536.0;
            sums[a * nh + h] = own[a] * near * weight;
            let regret = size * dice.halved(12) * (1.0 + dice.roll(1 << 16) as f32 / 65536.0);
            let ahead = !behind && (own[a] > 0.0 || dice.roll(4) == 0);
            regrets[a * nh + h] = if ahead { regret } else { -regret };
        }
    }
    [sums, regrets]
}

/// A solve after `rounds` rounds that nobody played.
fn made_up(mut s: Solve, seed: u64, rounds: u32) -> Solve {
    let mut dice = Dice(seed);
    macro_rules! fill {
        ($s:expr) => {{
            let spot = $s.spot.clone();
            for (i, n) in spot.tree.nodes.iter().enumerate() {
                if n.kind != KIND_ACTION || n.data_offset == NO_DATA {
                    continue;
                }
                let p = n.player as usize;
                let (na, at) = (n.num_children as usize, n.data_offset as usize);
                let [sums, regrets] = make_up(&mut dice, na, spot.hands[p].len());
                put(&mut $s.strat[p], i, at, &sums);
                put(&mut $s.regrets[p], i, at, &regrets);
            }
            $s.iteration = rounds;
        }};
    }
    match &mut s {
        Solve::Two(s) => fill!(s),
        Solve::Three(s) => fill!(s),
    }
    s
}

/// Lock every seventh decision: the first action a quarter of the time, and the
/// others evenly for the rest.
fn locked(mut s: Solve) -> Solve {
    macro_rules! lock {
        ($s:expr) => {{
            let spot = $s.spot.clone();
            for (i, n) in spot.tree.nodes.iter().enumerate().step_by(7) {
                let na = n.num_children as usize;
                if n.kind == KIND_ACTION && na > 1 {
                    let nh = spot.hands[n.player as usize].len();
                    let mut lock = vec![0.75 / (na - 1) as f32; na * nh];
                    lock[..nh].fill(0.25);
                    $s.locks.insert(i as u32, lock);
                }
            }
        }};
    }
    match &mut s {
        Solve::Two(s) => lock!(s),
        Solve::Three(s) => lock!(s),
    }
    s
}

const NONE: Menu = ("", "");
const TWO: [&str; 2] = [
    "TT,99,88,77,AKs,AQs,AJs:0.5,JTs,T9s,87s,AKo,KQo",
    "QQ:0.3,JJ,TT,AKs,KQs,QJs,T9s,98s,AQo",
];
const THREE: [&str; NP] = [
    "AA,KK,QQ,99,77,AQs,KQs,QJs,T9s,87s,AQo,A5s",
    "KK,JJ,TT,88,AKs,AQs,KQs,JTs,98s,KJs,AKo",
    "AA,QQ,JJ,99,66,AJs,KQs,QTs,JTs,76s,AQo",
];

/// Solves of every kind, by name.
fn cases(storage: Storage) -> Vec<(&'static str, Solve)> {
    let river = [NONE, NONE, ("33 75 a", "60")];
    // more actions than eight, which go into a second word
    let sizes = "10 20 30 40 50 60 70 80 90 100 110 120 130 140 150 160 170 180 190 200";
    let many = [NONE, NONE, (sizes, "")];
    let turn = [NONE, ("50", "60"), ("50 a", "60")];
    // more deals of the river than are packed at once, and nothing to decide there
    let deals = [NONE, (sizes, "40 60 80 100"), NONE];
    let flop = [("50", ""), ("66", ""), ("75", "a")];
    let two = |board, menus| Solve::two(board, TWO, menus, storage);
    let three = |board, menus| Solve::three(board, THREE, menus, storage);
    let without_symmetry = |mut s: Solve| {
        match &mut s {
            Solve::Two(s) => s.use_isomorphism = false,
            Solve::Three(s) => s.use_isomorphism = false,
        }
        s
    };
    let any = "22+,A2s+,K2s+,Q2s+,J2s+,T2s+,92s+,82s+,72s+,62s+,52s+,42s+,32s,A2o+,K9o+";
    let wide = Solve::two("KsQs2d7h7c", [any; 2], river, storage);
    vec![
        ("river", made_up(two("KsQs2d7h7c", river), 1, 57)),
        ("river, wide", made_up(wide, 2, 3)),
        ("river, 20 sizes", made_up(two("KsQs2d7h7c", many), 3, 900)),
        ("river, no rounds", made_up(two("KsQs2d7h7c", river), 4, 0)),
        ("river, nothing", two("KsQs2d7h7c", river)),
        ("turn", made_up(two("KsQs7d2d", turn), 5, 200)),
        (
            "turn, no symmetry",
            made_up(without_symmetry(two("KsQs7d2d", turn)), 6, 200),
        ),
        ("turn, locks", locked(made_up(two("KsQs2d7h", turn), 7, 31))),
        ("turn, 20 sizes", made_up(two("KsQs2d7h", deals), 14, 60)),
        ("flop", made_up(two("KsQs2d", flop), 8, 120)),
        ("flop, locks", locked(made_up(two("Ks7s2s", flop), 9, 1000))),
        ("three, river", made_up(three("Qs7h2d5c9h", river), 10, 40)),
        (
            "three, turn",
            made_up(three("Qs7s2h5s", [NONE, ("50", ""), ("75", "")]), 11, 77),
        ),
        (
            "three, turn, locks",
            locked(made_up(
                three("Qs7h2d5c", [NONE, ("50", ""), ("75", "")]),
                12,
                8,
            )),
        ),
    ]
}

// ---------------------------------------------------------------------------
// To the last bit
// ---------------------------------------------------------------------------

/// What 1.121.1 made of `cases`, of numbers in 32 bits and then in 16: the hash of
/// what is packed in the file, and of the solve that opens from it in 32 bits and in
/// 16.
const KNOWN: [[[u64; 3]; 14]; 2] = [
    [
        [0x6e2fd719e5a04642, 0x751e805e1261e46d, 0xd8efe35da6911fb0], // river
        [0xb1562c42e2408d24, 0xfd8daff1d84584a6, 0xaf40bb586b460feb], // river, wide
        [0x223281f847e7b95e, 0x4cbb6c90550e1c78, 0xde54f62511f6be82], // river, 20 sizes
        [0x3627e96d86ed83ab, 0x2945a730ee09644a, 0x48337d8a852089c7], // river, no rounds
        [0xbc45a50bbd36eada, 0xdc1a99e3a2e8bf08, 0x726269c8cdabf12e], // river, nothing
        [0x6c3c42e3fff2f465, 0x937ca21100783955, 0xa0c146d7d2a16ba1], // turn
        [0x7addb29cbc417145, 0x9a0d1bf7a4c3f415, 0x766a74c8c681ff63], // turn, no symmetry
        [0xc268fe8cd9ba7f4c, 0xf4f86b9958d50ea8, 0xbc4309fe8e1969d7], // turn, locks
        [0x533a1971401619b0, 0x56ff9d4ff5b92518, 0xc8ef08a8a348879f], // turn, 20 sizes
        [0xc89ced8b6ad67739, 0xa724f50630739ced, 0xbf317a9570cb927f], // flop
        [0xf44f862012da4dcc, 0x410f203734603a65, 0xbde04a764a94f6ac], // flop, locks
        [0x1b8d8eaa89b66e6a, 0x43b52e19dc5dc8d2, 0xb7c90490a6a881d5], // three, river
        [0x3e20c8891b529ac9, 0xdb9e3024c929fbcd, 0x88960ca5843f39e3], // three, turn
        [0x994236658014ed36, 0x58ef7301cee3b28f, 0x3bdc98a3acdc831a], // three, turn, locks
    ],
    [
        [0x8ace567b2489e763, 0x6580c7cac3801c06, 0xced4b6327b595313], // river
        [0xafaed715f0f45a11, 0x9981b97a2ea2591f, 0x2a9d343cfb3faa3f], // river, wide
        [0x0aa97e0b0a531260, 0xf361fb245969c19e, 0x8e1ef861f49f2ed0], // river, 20 sizes
        [0x4ddf4d650a01b2c7, 0x2a4dacdfc7a098f0, 0x68433e996c3b7b45], // river, no rounds
        [0xbc45a50bbd36eada, 0xdc1a99e3a2e8bf08, 0x726269c8cdabf12e], // river, nothing
        [0x9766d849ee403a85, 0x9fc9037e5ac46b46, 0x03c078d0544496c2], // turn
        [0x3acb9d66a7119a58, 0x7d5aa7e70201b8db, 0xcb509258a6b98d65], // turn, no symmetry
        [0x665ce3a520502e1b, 0xae3eaa86ea446f59, 0xb62273e031df25b7], // turn, locks
        [0x9ec323e2e71ce2c5, 0x14c647ccdae9a896, 0xb2074d2c8c6a6f72], // turn, 20 sizes
        [0xe36e42467f1fb535, 0xcc000cf9b740f0e5, 0x4d406c094d273e8f], // flop
        [0x8d6fa704f63329a5, 0xd3714471fcbede9e, 0xad9e5a1ac3ac11e8], // flop, locks
        [0x08bffd80626453ae, 0x0c8bd0a91ca22c7e, 0x723c2f4e73ce1345], // three, river
        [0x1a5a6344de33c4e7, 0xb7c850c1cdbab15f, 0x587aed2c8423c63c], // three, turn
        [0xbb61334b5376ce01, 0xe6938600b1d6e9c8, 0x1a791c4a8d1235bf], // three, turn, locks
    ],
];

/// Files in `fixtures`, for each engine from the fork that had small saves first
/// and from versions since, and what opened from them.
const FILES: [&str; 5] = [
    "small_save_v1.bin",
    "small_save_v2.bin",
    "small_save_three_v1.bin",
    "small_save_three_v2.bin",
    "small_save_three_v3.bin",
];
const KNOWN_FILES: [[u64; 2]; 5] = [
    [0x6f3a35fb059ae9d6, 0x60599df2f401aff5],
    [0x0cd08040d82eb73a, 0x0139ffae29a46b37],
    [0xef55c93f0634215d, 0x6f4b9830f1ac4641],
    [0xd51da7970afb0035, 0xedd47dd7ee9ea5ad],
    [0x1d56694057893cb7, 0xc9de0579937761c4],
];

#[test]
fn files_and_solves_are_what_they_were() {
    let mut wrong = 0;
    for (storage, known) in BOTH.into_iter().zip(KNOWN) {
        println!("{storage:?}");
        for ((name, s), known) in cases(storage).into_iter().zip(known) {
            let file = s.pack();
            let back = BOTH.map(|storage| s.unpack(&file, storage));
            let [wide, narrow] = back.each_ref().map(state);
            let is = [hash(packed(&file)), wide, narrow];
            println!(
                "[{:#018x}, {:#018x}, {:#018x}], // {name}",
                is[0], is[1], is[2]
            );
            wrong += (is != known) as usize;
            // a solve that opened is packed the same way again
            for back in back {
                assert!(packed(&back.pack()) == packed(&file), "{name}");
            }
        }
    }
    assert_eq!(wrong, 0, "solves that are not what they were");
}

#[test]
fn old_files_open_as_they_did() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    for (name, known) in FILES.into_iter().zip(KNOWN_FILES) {
        let path = folder.join(name);
        let players = if name.contains("three") { 3 } else { 2 };
        let is = BOTH.map(|storage| state(&open(&path, players, storage)));
        assert_eq!(is, known, "{name}");
    }
}

/// Blocks are packed side by side: who gets which must not matter.
#[test]
#[cfg_attr(debug_assertions, ignore = "slow in debug")]
fn the_number_of_threads_does_not_matter() {
    let flop = [("50", ""), ("66", ""), ("75", "a")];
    for storage in BOTH {
        let s = made_up(Solve::two("KsQs2d", TWO, flop, storage), 13, 60);
        let with = |threads: usize| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
            pool.build().unwrap().install(|| {
                let file = s.pack();
                let back = state(&s.unpack(&file, storage));
                (file, back)
            })
        };
        let one = with(1);
        for threads in [2, 3, 8] {
            assert!(with(threads) == one, "{threads} threads, {storage:?}");
        }
    }
}

/// RNR (free villain), 3-way player model (`ModelPlay`), and a 3-way flop all
/// round-trip idempotently and deterministically across thread counts.
#[test]
fn rnr_three_way_model_and_three_way_flop_roundtrip_and_determinism() {
    let stats = PostflopStats {
        contextual_betting: None,
        cbet: [60.0, 55.0, 50.0],
        fold_to_bet: [70.0, 70.0, 75.0],
        fold_to_pot: None,
        raise_bet: 0.0,
        donk: 30.0,
        bet_size: "min".into(),
        lead: None,
        stab: None,
        bet_pct: None,
    };

    // 1. Two-player turn with RNR + profile lock (`packs(player) == false`)
    let mut rnr = match Solve::two(
        "KsQs2d7h",
        TWO,
        [NONE, ("50", "60"), ("50 a", "60")],
        Storage::F32,
    ) {
        Solve::Two(s) => s,
        _ => unreachable!(),
    };
    (0..20).for_each(|_| rnr.iterate());
    rnr.lock_profile(1, &stats, None).unwrap();
    rnr.set_trust(Some(0.7)).unwrap();
    (0..20).for_each(|_| rnr.iterate());
    rnr.ensure_symmetric();
    let rnr = Solve::Two(rnr);

    // 2. Three-player turn with player model (`traces == false`)
    let mut mw_model = match Solve::three(
        "Qs7h2d5c",
        THREE,
        [NONE, ("50", ""), ("75", "")],
        Storage::F32,
    ) {
        Solve::Three(s) => s,
        _ => unreachable!(),
    };
    (0..20).for_each(|_| mw_model.iterate());
    mw_model.lock_profile(1, &stats, None).unwrap();
    (0..20).for_each(|_| mw_model.iterate());
    mw_model.ensure_symmetric();
    let mw_model = Solve::Three(mw_model);

    // 3. Compact three-player flop (tests 3-way multi-street pipelined pack/unpack)
    let small_three = ["AA,KQs,87s", "QQ,JTs,A5s", "KK,77,A9s"];
    let mw_flop = made_up(
        Solve::three(
            "Qs7h2d",
            small_three,
            [("50", ""), ("66", ""), ("75", "")],
            Storage::Compressed,
        ),
        17,
        24,
    );

    for (name, s) in [
        ("two_rnr", rnr),
        ("three_model", mw_model),
        ("three_flop", mw_flop),
    ] {
        let run = |threads: usize| {
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
            pool.build().unwrap().install(|| {
                let file = s.pack();
                let back = s.unpack(&file, Storage::F32);
                let repack = back.pack();
                assert!(packed(&repack) == packed(&file), "{name}: repack mismatch");
                (file, state(&back))
            })
        };
        let one = run(1);
        let four = run(4);
        assert!(one == four, "{name}: thread-count mismatch");
    }
}
