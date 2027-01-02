//! What an AMD card must show before it is trusted with a solve, and the
//! report `solve-cli hip-check` prints.
//!
//! Only one kind of AMD card has run this code so far. So the first solve of
//! every process waits for two small checks (`passed`): that the card runs
//! threads, shared memory and arguments the way the kernels take for granted
//! (selftest.cu), and that a small turn spot or preflop game comes out as on
//! the CPU, once for every set of kernels. A card that fails is not used, and
//! whoever asked for it solves on the CPU with the reason in its message. In a
//! program with something to lose a second one goes first (apart.rs).

mod four;
mod lab;
mod three;

use std::{
    cell::Cell,
    sync::{Arc, Mutex, MutexGuard},
    time::Instant,
};

use super::{apart, card, driver, driver::longest_piece, library::libraries, nvrtc};
use crate::{
    device::{
        driver::{CudaContext, CudaModule, CudaSlice, CudaStream, LaunchConfig, PushKernelArg},
        nvrtc::compile_ptx_with_opts,
    },
    gpu::{e, GpuSolver, HuGpuOptions, RiverMode},
    icm::postflop::PostflopIcm,
    query::PostflopStats,
    seven_deuce::SevenDeucePrize,
    tree::parse_sizes,
    LockMode, PathStep, Solver, Spot, SpotConfig, Storage, StreetSizing, TreeConfig,
};

/// The sets of kernels, each checked when first needed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kernels {
    /// `selftest.cu`: what all the others take for granted, so it goes first
    Basics,
    /// `gpu/kernels.cu`
    Normal,
    /// `gpu/kernels_q.cu`, for solves too big for the card in f32
    Small,
    /// `gpu/seven_deuce.cu`: two players and a prize for 7-2
    SevenDeuce,
    /// the same in small numbers
    SevenDeuceSmall,
    /// `multiway/kernels.cu`
    Three,
    /// the same in small numbers
    ThreeSmall,
    /// The Preflop Lab's `preflop/kernels.cu` and what is made of it, for every
    /// game. Each set below is for games with what it is named after
    Lab,
    /// Seats with different stacks, and so side pots: `static_cdf/side_pots.cu`
    LabStacks,
    /// `removal.cu`
    LabBlockers,
    /// `icm.cu`
    LabPrizes,
    /// `seven_deuce.cu`
    LabSevenDeuce,
    /// `rnr.cu`
    LabTrust,
    /// `net.cu` and `leafnet.cu`
    LabNet,
    /// `leaf3.cu`
    LabThreeWayNet,
    /// `leaf_icm.cu`
    LabPayoutNet,
    /// `multiway4/kernels.cu`
    Four,
}

impl Kernels {
    /// All of them, each at its number.
    pub(super) const ALL: [Kernels; 17] = [
        Kernels::Basics,
        Kernels::Normal,
        Kernels::Small,
        Kernels::SevenDeuce,
        Kernels::SevenDeuceSmall,
        Kernels::Three,
        Kernels::ThreeSmall,
        Kernels::Lab,
        Kernels::LabStacks,
        Kernels::LabBlockers,
        Kernels::LabPrizes,
        Kernels::LabSevenDeuce,
        Kernels::LabTrust,
        Kernels::LabNet,
        Kernels::LabThreeWayNet,
        Kernels::LabPayoutNet,
        Kernels::Four,
    ];
}

thread_local! {
    /// The check itself solves on the card.
    static CHECKING: Cell<bool> = const { Cell::new(false) };
}

struct Checking;

impl Checking {
    fn start() -> Checking {
        CHECKING.set(true);
        Checking
    }
}

impl Drop for Checking {
    fn drop(&mut self) {
        CHECKING.set(false);
    }
}

/// What is known of each set.
static KNOWN: [Mutex<Known>; Kernels::ALL.len()] = [const { Mutex::new(None) }; Kernels::ALL.len()];

type Known = Option<Result<(), String>>;

fn known(kernels: Kernels) -> MutexGuard<'static, Known> {
    KNOWN[kernels as usize]
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// Whether it is known already, without asking the card, that nothing can be
/// solved on it: no compiler for its kernels, it failed the check, or it was
/// lost. The app then plans for the CPU, as without a card.
pub fn hopeless() -> bool {
    trouble().is_some()
}

/// The same, and why.
pub fn trouble() -> Option<String> {
    known_trouble(&[])
}

/// The same for the Preflop Lab.
pub fn lab_refused() -> Option<String> {
    known_trouble(&[Kernels::Lab])
}

/// The same for three players in small numbers.
pub fn small_three_refused() -> Option<String> {
    known_trouble(&[Kernels::ThreeSmall])
}

/// The same for four players.
pub fn four_refused() -> Option<String> {
    known_trouble(&[Kernels::Four])
}

/// Whether the card has passed the check of `kernels`. Does not wait for one that
/// is under way.
pub fn has_passed(kernels: Kernels) -> bool {
    let known = KNOWN[kernels as usize].try_lock();
    known.is_ok_and(|known| matches!(*known, Some(Ok(()))))
}

/// What is known against solving with `needed`: a failed check, that there is no
/// compiler here, or that the card was lost.
fn known_trouble(needed: &[Kernels]) -> Option<String> {
    if CHECKING.get() || !crate::device::is_amd() {
        return None;
    }
    if super::lost() {
        return driver::answers().err();
    }
    // (while the check runs, nothing is known)
    let said = |set| KNOWN[set as usize].try_lock().ok()?.clone();
    against(needed, said).or_else(|| card::compiler().err())
}

/// What the checks `said` against solving with `needed`. A card that got two
/// players wrong is used for nothing at all.
fn against(needed: &[Kernels], said: impl Fn(Kernels) -> Known) -> Option<String> {
    let always = [Kernels::Basics, Kernels::Normal];
    let mut sets = always.iter().chain(needed);
    sets.find_map(|&set| said(set)?.err())
}

/// Whether the card may solve with `kernels`. Checked once: a wrong result is
/// remembered for good, a card that could not be asked (full, busy) is asked
/// again next time. Always `Ok` on an NVIDIA card.
pub fn passed(kernels: Kernels) -> Result<(), String> {
    all_passed(&[kernels])
}

/// [`passed`] for a solve that needs several sets.
pub fn all_passed(needed: &[Kernels]) -> Result<(), String> {
    if CHECKING.get() || !crate::device::is_amd() {
        return Ok(());
    }
    if cfg!(feature = "gpu") && !super::driver_installed() {
        // (a program for either make: nothing says it should be an AMD card)
        return Err("no NVIDIA or AMD graphics card found".into());
    }
    if let Some(why) = super::crashed() {
        return Err(why.into());
    }
    let mut sets = vec![Kernels::Basics];
    sets.extend(needed.iter().filter(|&&set| set != Kernels::Basics));
    if !super::lost() {
        if let Some(why) = against(needed, |set| known(set).clone()) {
            return Err(why);
        }
        let mut new = sets.clone();
        new.retain(|&set| known(set).is_none());
        if let Err((set, why)) = apart::may_check(&new) {
            *known(set) = Some(Err(why.clone()));
            return Err(why);
        }
    }
    // every solve comes by here: one after the card was lost ends with that
    driver::answers()?;
    sets.into_iter().try_for_each(here)
}

/// The check of one set in this program.
fn here(kernels: Kernels) -> Result<(), String> {
    let mut known = known(kernels);
    if let Some(result) = known.as_ref() {
        return result.clone();
    }
    let _checking = Checking::start();
    let result = match kernels {
        Kernels::Basics => SelfTest::basics(),
        Kernels::Normal => Case::SELF_CHECK.run().map(drop),
        Kernels::Small => Case::SELF_CHECK_SMALL.run().map(drop),
        Kernels::SevenDeuce => Case::SEVEN_DEUCE.run().map(drop),
        Kernels::SevenDeuceSmall => Case::SEVEN_DEUCE_SMALL.run().map(drop),
        Kernels::Three => SelfTest::wide()
            .and_then(|()| (three::Case::SELF_CHECK.iter()).try_for_each(|s| s.run().map(drop))),
        Kernels::ThreeSmall => three::Case::SELF_CHECK_SMALL.run().map(drop),
        Kernels::Lab => (lab::Case::SELF_CHECK.iter()).try_for_each(|game| game.run().map(drop)),
        Kernels::LabStacks => lab::Case::STACKS.run().map(drop),
        Kernels::LabBlockers => lab::Case::BLOCKERS.run().map(drop),
        Kernels::LabPrizes => (lab::Case::PRIZES.iter()).try_for_each(|game| game.run().map(drop)),
        Kernels::LabSevenDeuce => lab::Case::SEVEN_DEUCE.run().map(drop),
        Kernels::LabTrust => lab::Case::TRUST.run().map(drop),
        Kernels::LabNet => lab::Case::NET.run().map(drop),
        Kernels::LabThreeWayNet => lab::Case::THREE_WAY_NET.run().map(drop),
        Kernels::LabPayoutNet => lab::Case::PAYOUT_NET.run().map(drop),
        Kernels::Four => (four::Case::SELF_CHECK.iter()).try_for_each(|s| s.run().map(drop)),
    };
    match result {
        Ok(()) => {
            *known = Some(Ok(()));
            Ok(())
        }
        Err(Trouble::Wrong(why)) => {
            let why = format!("this AMD card failed GTOpen's own check and is not used: {why}");
            *known = Some(Err(why.clone()));
            Err(why)
        }
        Err(Trouble::Card(why)) => {
            if let Some(log) = nvrtc::for_good(&why) {
                eprintln!("AMD card: {why}\n{log}");
                *known = Some(Err(why.clone()));
            }
            Err(why)
        }
    }
}

/// Why a check did not pass.
#[derive(Debug)]
enum Trouble {
    /// The card answered, and not what it should have.
    Wrong(String),
    /// A call failed.
    Card(String),
}

impl Trouble {
    fn text(self) -> String {
        match self {
            Trouble::Wrong(s) => format!("wrong result: {s}"),
            Trouble::Card(s) => s,
        }
    }
}

type Checked<T = ()> = Result<T, Trouble>;

fn failed(e: impl std::fmt::Debug) -> Trouble {
    Trouble::Card(format!("{e:?}"))
}

/// The kernels of selftest.cu, loaded.
struct SelfTest {
    stream: Arc<CudaStream>,
    module: Arc<CudaModule>,
}

impl SelfTest {
    fn new() -> Result<SelfTest, String> {
        let context = CudaContext::new(0).map_err(e)?;
        let program = compile_ptx_with_opts(super::SELF_TEST, Default::default()).map_err(e)?;
        Ok(SelfTest {
            stream: context.new_stream().map_err(e)?,
            module: context.load_module(program).map_err(e)?,
        })
    }

    /// What every kernel takes for granted.
    fn basics() -> Checked {
        let test = SelfTest::new().map_err(Trouble::Card)?;
        test.warp()?;
        test.shared(1326)?;
        test.arguments()
    }

    /// Three players with wide ranges need nearly all the shared memory a
    /// block can have (the 2 KB left are for a kernel's fixed arrays).
    fn wide() -> Checked {
        let most = card::card().map_err(Trouble::Card)?.shared_memory as usize;
        SelfTest::new()
            .map_err(Trouble::Card)?
            .shared((most - 2048) / 4)
    }

    fn config(blocks: u32, threads: u32, shared: u32) -> LaunchConfig {
        LaunchConfig {
            grid_dim: (blocks, 1, 1),
            block_dim: (threads, 1, 1),
            shared_mem_bytes: shared,
        }
    }

    /// Copies there, on the card and back, and clearing: needs no kernel.
    fn memory() -> Checked {
        let context = CudaContext::new(0).map_err(failed)?;
        let stream = context.new_stream().map_err(failed)?;
        let numbers: Vec<f32> = (0..100_000).map(|i| i as f32).collect();
        let first = stream.clone_htod(&numbers).map_err(failed)?;
        let mut second: CudaSlice<f32> = stream.alloc_zeros(100_000).map_err(failed)?;
        stream
            .memcpy_dtod(&first.slice(50_000..), &mut second.slice_mut(10..50_010))
            .map_err(failed)?;
        stream
            .memset_zeros(&mut second.slice_mut(20..30))
            .map_err(failed)?;
        let got = stream.clone_dtoh(&second).map_err(failed)?;
        let want = |i: usize| match i {
            10..20 | 30..50_010 => numbers[50_000 + i - 10],
            _ => 0.0,
        };
        match got.iter().enumerate().find(|&(i, &x)| x != want(i)) {
            None => Ok(()),
            Some((i, x)) => Err(Trouble::Wrong(format!(
                "number {i} is {x}, not {}",
                want(i)
            ))),
        }
    }

    /// Waves of 32, and shuffles and votes inside them.
    fn warp(&self) -> Checked {
        let kernel = self.module.load_function("st_warp").map_err(failed)?;
        let out: CudaSlice<u32> = self.stream.alloc_zeros(11 * 128).map_err(failed)?;
        // SAFETY: eleven words for each of 128 threads.
        unsafe {
            self.stream
                .launch_builder(&kernel)
                .arg(&out)
                .launch(Self::config(1, 128, 0))
                .map_err(failed)?;
        }
        check_warp(&self.stream.clone_dtoh(&out).map_err(failed)?).map_err(Trouble::Wrong)
    }

    /// Shared memory for `n` numbers, sized at launch beside a fixed array,
    /// with barriers.
    fn shared(&self, n: usize) -> Checked {
        let kernel = self.module.load_function("st_shared").map_err(failed)?;
        let numbers: Vec<f32> = (0..n).map(|i| (i % 7) as f32).collect();
        let want: f32 = numbers.iter().sum();
        let input = self.stream.clone_htod(&numbers).map_err(failed)?;
        let out: CudaSlice<f32> = self.stream.alloc_zeros(300).map_err(failed)?;
        // SAFETY: n numbers in, one out per block, n floats of shared memory.
        unsafe {
            self.stream
                .launch_builder(&kernel)
                .arg(&input)
                .arg(&out)
                .arg(&(n as i32))
                .launch(Self::config(300, 128, 4 * n as u32))
                .map_err(failed)?;
        }
        let got = self.stream.clone_dtoh(&out).map_err(failed)?;
        match got.iter().enumerate().find(|&(i, &x)| x != want + i as f32) {
            None => Ok(()),
            Some((i, x)) => Err(Trouble::Wrong(format!(
                "shared memory: block {i} added up to {x}, not {}",
                want + i as f32
            ))),
        }
    }

    /// Arguments of 4 and 8 bytes in one call.
    fn arguments(&self) -> Checked {
        let kernel = self.module.load_function("st_args").map_err(failed)?;
        let out: CudaSlice<u64> = self.stream.alloc_zeros(6).map_err(failed)?;
        let pointer = 0x1234_5678_9abc_def0u64;
        // SAFETY: six words out; `pointer` is only written down.
        unsafe {
            self.stream
                .launch_builder(&kernel)
                .arg(&out)
                .arg(&-3i32)
                .arg(&pointer)
                .arg(&1.5f32)
                .arg(&i64::MIN)
                .arg(&7i32)
                .launch(Self::config(2, 32, 0))
                .map_err(failed)?;
        }
        let got = self.stream.clone_dtoh(&out).map_err(failed)?;
        let want = [
            -3i64 as u64,
            pointer,
            1.5f32.to_bits() as u64,
            i64::MIN as u64,
            7,
            8,
        ];
        if got == want {
            Ok(())
        } else {
            Err(Trouble::Wrong(format!(
                "arguments arrived as {got:x?}, not {want:x?}"
            )))
        }
    }

    /// One buffer of more than 4 GB, written past that point. What it found.
    fn far(&self, free: usize) -> Checked<String> {
        const WORDS: usize = 1_150_000_000;
        if free < WORDS * 4 + (1 << 30) {
            return Ok("skipped: less than 5.7 GB free".into());
        }
        let kernel = self.module.load_function("st_far").map_err(failed)?;
        let far: CudaSlice<f32> = self.stream.alloc_zeros(WORDS).map_err(failed)?;
        let at = WORDS - 1000;
        // SAFETY: the last 1000 words of the buffer.
        unsafe {
            self.stream
                .launch_builder(&kernel)
                .arg(&far)
                .arg(&(at as u64))
                .arg(&5f32)
                .arg(&1000i32)
                .launch(Self::config(8, 128, 0))
                .map_err(failed)?;
        }
        let end = self.stream.clone_dtoh(&far.slice(at..)).map_err(failed)?;
        // where a 32-bit offset would have landed
        let low = (at * 4) % (1 << 32) / 4;
        let low = self
            .stream
            .clone_dtoh(&far.slice(low..low + 1000))
            .map_err(failed)?;
        let right = end.iter().enumerate().all(|(i, &x)| x == 5.0 + i as f32);
        if right && low.iter().all(|&x| x == 0.0) {
            Ok("a buffer of 4.6 GB is written where it should be".into())
        } else {
            Err(Trouble::Wrong(
                "writes past 4 GB of a buffer land elsewhere".into(),
            ))
        }
    }
}

/// What `st_warp` wrote: see there.
fn check_warp(words: &[u32]) -> Result<(), String> {
    for (t, w) in words.chunks(11).enumerate() {
        if w[0] != 32 {
            return Err(format!(
                "the kernels run in waves of {} threads; they are written for 32",
                w[0]
            ));
        }
        let lane = t % 32;
        if w[1] != lane as u32 {
            return Err(format!("thread {t} runs in lane {}, not {lane}", w[1]));
        }
        // whose number each shuffle gives: past an end of the wave a lane
        // keeps its own
        let up = |by| if lane >= by { t - by } else { t };
        let down = |by| if lane + by < 32 { t + by } else { t };
        for (what, from, got) in [
            ("shuffle up by 1", up(1), w[2]),
            ("shuffle up by 16", up(16), w[3]),
            ("shuffle down by 1", down(1), w[4]),
            ("shuffle down by 16", down(16), w[5]),
            ("swap with the next lane", t ^ 1, w[6]),
            ("swap with lane + 16", t ^ 16, w[7]),
            ("shuffle from lane 31", t - lane + 31, w[8]),
            ("shuffle from lane 0", t - lane, w[9]),
        ] {
            if got != from as u32 + 1 {
                return Err(format!(
                    "a {what} gave thread {t} the value {got}, not {}",
                    from + 1
                ));
            }
        }
        let votes = (t >= 32) as u32 | ((t < 64) as u32) << 1;
        if w[10] != votes {
            return Err(format!(
                "thread {t} saw its wave vote {}, not {votes}",
                w[10]
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Extra {
    None,
    /// The player in position always calls the first bet.
    Lock,
    /// The first player bets half the time ("least exploitable" that way).
    Fit,
    /// A player who folds too much, believed at 60%.
    Trust,
}

/// One small spot solved on the CPU and on the card.
#[derive(Clone, Copy, Debug)]
struct Case {
    name: &'static str,
    board: &'static str,
    /// The pot is 100.
    stack: f64,
    rake: bool,
    /// Tournament prizes.
    icm: bool,
    /// Money that changes hands with the pot, another amount for each player.
    side_game: bool,
    /// A prize for winning with 7-2, and both players hold some.
    seven_deuce: bool,
    suits: bool,
    extra: Extra,
    small: Option<RiverMode>,
    cards_per_group: Option<usize>,
    rounds: u32,
}

impl Case {
    const PLAIN: Case = Case {
        name: "river",
        board: "Ks9h5d3c2s",
        stack: 200.0,
        rake: false,
        icm: false,
        side_game: false,
        seven_deuce: false,
        suits: true,
        extra: Extra::None,
        small: None,
        cards_per_group: None,
        rounds: 200,
    };
    const SELF_CHECK: Case = Case {
        name: "turn, rake",
        // (diamonds and spades are alike there, and one is solved for both)
        board: "Kh9h5c2h",
        rake: true,
        rounds: 100,
        ..Case::PLAIN
    };
    const SELF_CHECK_SMALL: Case = Case {
        name: "turn, small numbers",
        board: "Kh9d5c2h",
        small: Some(RiverMode::CompactU8Sqrt),
        rounds: 100,
        ..Case::PLAIN
    };
    const SEVEN_DEUCE: Case = Case {
        name: "turn, rake and seven-deuce",
        seven_deuce: true,
        ..Case::SELF_CHECK
    };
    const SEVEN_DEUCE_SMALL: Case = Case {
        name: "turn, small numbers and seven-deuce",
        seven_deuce: true,
        ..Case::SELF_CHECK_SMALL
    };
    const ALL: [Case; 17] = [
        Case::PLAIN,
        Case {
            name: "river, rake",
            rake: true,
            ..Case::PLAIN
        },
        Case::SELF_CHECK,
        Case {
            name: "turn, tournament prizes (ICM)",
            board: "Kh9d5c2h",
            icm: true,
            rounds: 100,
            ..Case::PLAIN
        },
        Case {
            name: "turn, rake and a side game",
            side_game: true,
            ..Case::SELF_CHECK
        },
        Case::SEVEN_DEUCE,
        Case::SEVEN_DEUCE_SMALL,
        Case {
            name: "turn, every suit by itself",
            suits: false,
            ..Case::SELF_CHECK
        },
        Case {
            name: "flop",
            board: "Ks7h2d",
            stack: 60.0,
            rounds: 40,
            ..Case::PLAIN
        },
        Case {
            name: "flop with like suits",
            board: "Ks7s2d",
            stack: 60.0,
            rounds: 40,
            ..Case::PLAIN
        },
        Case {
            name: "river with a locked node",
            extra: Extra::Lock,
            ..Case::PLAIN
        },
        Case {
            name: "river with a player model (fit)",
            extra: Extra::Fit,
            rounds: 400,
            ..Case::PLAIN
        },
        Case {
            name: "turn, trusting a read",
            board: "Kh9d5c2h",
            extra: Extra::Trust,
            rounds: 100,
            ..Case::PLAIN
        },
        Case {
            name: "turn, deeper",
            board: "Kh9d5c2h",
            stack: 500.0,
            rounds: 60,
            ..Case::PLAIN
        },
        Case {
            name: "flop in 16 bits",
            board: "Ks7h2d",
            stack: 60.0,
            small: Some(RiverMode::Exact16),
            rounds: 40,
            ..Case::PLAIN
        },
        Case {
            name: "flop with 8-bit rivers",
            board: "Ks7h2d",
            stack: 60.0,
            small: Some(RiverMode::CompactU8Sqrt),
            rounds: 40,
            ..Case::PLAIN
        },
        Case {
            name: "flop, ten turn cards at a time",
            board: "Ks7h2d",
            stack: 60.0,
            cards_per_group: Some(10),
            rounds: 40,
            ..Case::PLAIN
        },
    ];

    fn solver(&self) -> Result<Solver, String> {
        let bets = |bet: &str, raise: &str| -> Result<StreetSizing, String> {
            Ok(StreetSizing {
                bet: parse_sizes(bet)?,
                raise: parse_sizes(raise)?,
                donk: vec![],
            })
        };
        let sizing =
            || -> Result<_, String> { Ok([bets("75", "")?, bets("75", "")?, bets("75", "100")?]) };
        // not the same number of hands, and some held only in part
        let mut ranges = [
            "AA,KK,99,AK,KQ:0.5,QJs,JTs,T8s,76s,A5s".to_string(),
            "AK,KQ,KJ,QQ:0.25,JJ,TT,A9s,98s,55".to_string(),
        ];
        if self.seven_deuce {
            ranges[0] += ",72";
            ranges[1] += ",72o:0.6";
        }
        let [range_oop, range_ip] = ranges;
        let spot = Spot::new(SpotConfig {
            board: self.board.into(),
            range_oop,
            range_ip,
            tree: TreeConfig {
                starting_pot: 100.0,
                effective_stack: self.stack,
                rake_pct: if self.rake { 0.05 } else { 0.0 },
                rake_cap: if self.rake { 3.0 } else { 0.0 },
                oop: sizing()?,
                ip: sizing()?,
                icm: self.icm.then(|| PostflopIcm {
                    before_hand: None,
                    payouts: vec![50.0, 30.0, 20.0],
                    behind: Some(vec![200.0, 310.0]),
                    others: vec![120.0, 250.0],
                    field_groups: vec![],
                    bounties: None,
                }),
                side_gains: (self.side_game).then(|| vec![vec![60.0, -60.0], vec![-20.0, 40.0]]),
                seven_deuce: (self.seven_deuce).then_some(SevenDeucePrize {
                    gain: 80.0,
                    pay: 40.0,
                    suited: true,
                }),
                ..Default::default()
            },
        })?;
        let storage = match self.small {
            Some(_) => Storage::Compressed,
            None => Storage::F32,
        };
        let mut solver = Solver::with_storage(Arc::new(spot), storage);
        solver.use_isomorphism = self.suits;
        if self.extra != Extra::None {
            // locks and models start from a strategy
            (0..40).for_each(|_| solver.iterate());
        }
        match self.extra {
            Extra::None => {}
            Extra::Lock => {
                let after_a_bet = [PathStep::Action { index: 1 }];
                let actions = solver.node_view(&after_a_bet)?.actions.len();
                let mut freqs = vec![0.0; actions];
                freqs[1] = 1.0;
                solver.lock_node(&after_a_bet, LockMode::Range { freqs }, "calls".into())?;
            }
            Extra::Fit => {
                solver.add_fit(&[], &[0.5, 0.5], "bets half".into())?;
                solver.prepare_fits();
            }
            Extra::Trust => {
                let folds = PostflopStats {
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
                solver.lock_profile(1, &folds, None)?;
                solver.set_trust(Some(0.6))?;
            }
        }
        Ok(solver)
    }

    /// Solve it on both and compare. In words, how close they were.
    fn run(&self) -> Checked<String> {
        let mut cpu = self.solver().map_err(Trouble::Card)?;
        let mut host = self.solver().map_err(Trouble::Card)?;
        let options = HuGpuOptions {
            small: self.small,
            max_cards_per_group: self.cards_per_group,
            ..Default::default()
        };
        let mut gpu = GpuSolver::with_options(&host, &options).map_err(Trouble::Card)?;
        let start = Instant::now();
        for _ in 0..self.rounds {
            gpu.iterate().map_err(Trouble::Card)?;
        }
        gpu.synchronize().map_err(Trouble::Card)?;
        let took = start.elapsed().as_secs_f64();
        // twice: the second time is asked for from a recording
        let measured = [0; 2].map(|_| gpu.exploitability(&host));
        gpu.sync_to_cpu(&mut host).map_err(Trouble::Card)?;
        if self.extra == Extra::Fit {
            gpu.download_fits(&mut host).map_err(Trouble::Card)?;
        }
        (0..self.rounds).for_each(|_| cpu.iterate());
        // (the pot is 100: chips are percent)
        let of_cards = host.exploitability();
        let of_cpu = cpu.exploitability();
        // smaller numbers are coarser
        let (same, behind) = if self.small.is_some() {
            (0.05, 0.4)
        } else {
            (0.01, 0.15)
        };
        for x in measured {
            let x = x.map_err(Trouble::Card)?;
            let apart = (x - of_cards).abs();
            if apart.is_nan() || apart >= same {
                return Err(Trouble::Wrong(format!(
                    "{}: the card measures its own solve at {x:.4}% of the pot, the CPU measures \
                     the same solve at {of_cards:.4}%",
                    self.name
                )));
            }
        }
        if of_cards.is_nan() || of_cards >= of_cpu + behind {
            return Err(Trouble::Wrong(format!(
                "{}: after {} rounds the card is {of_cards:.3}% of the pot from equilibrium, the \
                 CPU {of_cpu:.3}%",
                self.name, self.rounds
            )));
        }
        Ok(format!(
            "{of_cards:.4}% of the pot (CPU {of_cpu:.4}%) after {} rounds, {:.2} ms each",
            self.rounds,
            took * 1e3 / self.rounds as f64
        ))
    }
}

/// How long the card was kept busy without a wait since `longest_piece` was
/// last asked, beside what Windows allows (driver.rs, `Piece`).
fn at_a_stretch() -> String {
    format!(
        "{:.0} ms at most without a pause (Windows allows 2,000)",
        longest_piece().as_secs_f64() * 1e3
    )
}

/// `v` as HIP writes its version: 70253211 is 7.2.53211.
fn version(v: i32) -> String {
    format!("{}.{}.{}", v / 10_000_000, v / 100_000 % 100, v % 100_000)
}

/// A panic is a finding too, and the next spot may still work.
fn tried(run: impl FnOnce() -> Checked<String> + std::panic::UnwindSafe) -> Result<String, String> {
    std::panic::catch_unwind(run)
        .map(|result| result.map_err(Trouble::text))
        .unwrap_or_else(|_| Err("the program broke off (the message is above)".into()))
}

/// `solve-cli hip-check`: everything about the card and whether each engine
/// works on it, a line at a time to `say`. Goes on after a failure. `timed`:
/// also how fast it is, on a spot that a stand-in card would take hours for.
/// True when the engines that are there all passed.
pub fn report(timed: bool, say: &mut dyn FnMut(&str)) -> bool {
    let _checking = Checking::start();
    say("GTOpen check of solving on an AMD card");
    say(&format!(
        "  system: {} {}",
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
    if !crate::device::is_amd() {
        say("  this computer has an NVIDIA card, which GTOpen uses: nothing to check");
        say("RESULT: FAIL (no AMD card in use)");
        return false;
    }
    // (without them the Preflop Lab's games look wrong, and it is not the card)
    if !crate::files::shipped("cache/leaf_net_v4.bin").exists() {
        say("  GTOpen's `cache` folder is not here: start this in GTOpen's own folder");
        say("RESULT: FAIL (files of GTOpen are missing, the card was not tried)");
        return false;
    }
    let libraries = libraries();
    say("libraries:");
    for line in &libraries.tried {
        say(&format!("  {line}"));
    }
    if let Err(problem) = &libraries.runtime {
        say(&format!("  PROBLEM: {problem}"));
    }
    if let Err(problem) = &libraries.compiler {
        say(&format!("  PROBLEM: {problem}"));
    }
    if let Ok(runtime) = card::runtime() {
        let (mut api, mut driver) = (0, 0);
        // SAFETY: out-pointers to locals.
        unsafe {
            (runtime.hipRuntimeGetVersion)(&mut api);
            (runtime.hipDriverGetVersion)(&mut driver);
        }
        say(&format!(
            "  HIP runtime {} ({api}), driver {driver}",
            version(api)
        ));
    }
    say("cards:");
    match card::cards() {
        Ok(cards) => {
            for c in &cards {
                say(&format!(
                    "  {}: {} ({}), {} MB, {} compute units, waves of {}, {} KB shared memory \
                     per block, {} threads per block{}",
                    c.ordinal,
                    c.name,
                    if c.arch.is_empty() { "?" } else { &c.arch },
                    c.memory / 1_000_000,
                    c.units,
                    c.wave,
                    c.shared_memory / 1024,
                    c.threads_per_block,
                    if c.integrated { ", integrated" } else { "" }
                ));
            }
        }
        Err(e) => say(&format!("  PROBLEM: {e}")),
    }
    let card = match card::card() {
        Ok(card) => card,
        Err(e) => {
            say(&format!("  no card to solve on: {e}"));
            say("RESULT: FAIL (no usable AMD card)");
            return false;
        }
    };
    say(&format!("  used: {} ({})", card.name, card.ordinal));
    let free = match card::memory(card) {
        Ok((free, total)) => {
            // (Windows' driver leaves out what other programs have)
            let left = super::left_now().map_or(free, |left| free.min(left as usize));
            say(&format!(
                "  memory: {} MB, {} MB of it not in use now",
                total / 1_000_000,
                left / 1_000_000
            ));
            free
        }
        Err(e) => {
            say(&format!("  PROBLEM: {e}"));
            0
        }
    };

    let failures = Cell::new(0);
    let tell = |say: &mut dyn FnMut(&str), name: &str, result: Result<String, String>| match result
    {
        Ok(what) if what.is_empty() => say(&format!("  PASS  {name}")),
        Ok(what) => say(&format!("  PASS  {name}: {what}")),
        Err(why) => {
            failures.set(failures.get() + 1);
            say(&format!("  FAIL  {name}: {why}"));
        }
    };

    say("the card's memory:");
    tell(
        say,
        "copies and clearing",
        SelfTest::memory()
            .map(|()| String::new())
            .map_err(Trouble::text),
    );
    if card::compiler().is_err() {
        say("The kernels cannot be compiled on this computer, so nothing can be solved on the");
        say("card yet and GTOpen solves on the CPU. A newer graphics driver brings the compiler.");
        say("RESULT: FAIL (AMD's compiler is missing: update the AMD graphics driver)");
        return false;
    }

    say("the kernels:");
    let texts = super::texts().unwrap_or_else(|e| {
        tell(say, "putting the kernels together", Err(e));
        Vec::new()
    });
    // the engines, and what the names of their kernel texts begin with
    let engines = [
        ("two-player postflop", "two players"),
        ("three-player postflop", "three players"),
        ("four-player postflop", "four players"),
        ("Preflop Lab", "preflop"),
    ];
    let mut failed = [0; 4];
    for (name, source) in &texts {
        let start = Instant::now();
        let result = nvrtc::compile_ptx_with_opts(source, Default::default())
            .map(|p| {
                let log = match p.log.is_empty() {
                    true => String::new(),
                    false => format!("; the compiler said:\n{}", p.log),
                };
                let (kb, time) = (p.code.len() / 1024, start.elapsed().as_secs_f64());
                format!("{kb} KB in {time:.1} s{log}")
            })
            .map_err(|e| format!("{e:?}\n{}", e.log));
        let of = |(_, texts): &(&str, &str)| name.starts_with(texts);
        if let (Err(_), Some(engine)) = (&result, engines.iter().position(of)) {
            failed[engine] += 1;
        }
        tell(say, name, result);
    }

    let plain = |r: Checked| r.map(|()| String::new()).map_err(Trouble::text);
    say("the card's basics:");
    match SelfTest::new() {
        Ok(test) => {
            tell(say, "waves of 32 threads and shuffles", plain(test.warp()));
            tell(say, "shared memory and barriers", plain(test.shared(1326)));
            tell(say, "kernel arguments", plain(test.arguments()));
            tell(
                say,
                "buffers over 4 GB",
                test.far(free).map_err(Trouble::text),
            );
        }
        Err(e) => tell(say, "small test kernels", Err(e)),
    }

    // what all of them need
    let shared = failures.get() - failed.iter().sum::<i32>();
    let mut before = failures.get();
    // how many more failed since this was last asked
    let mut own = || failures.get() - std::mem::replace(&mut before, failures.get());
    say("two-player postflop, against the CPU:");
    for case in Case::ALL {
        tell(say, case.name, tried(|| case.run()));
    }
    failed[0] += own();
    say("three-player postflop, against the CPU:");
    let wide = "nearly all the shared memory of a block";
    tell(say, wide, plain(SelfTest::wide()));
    for case in three::Case::ALL {
        tell(say, case.name, tried(|| case.run()));
    }
    if timed {
        tell(say, "speed on a middle-sized flop", tried(three::speed));
    }
    failed[1] += own();
    say("four-player postflop, against the CPU:");
    for case in four::Case::SELF_CHECK.iter().chain(&four::Case::MORE) {
        tell(say, case.name, tried(|| case.run()));
    }
    if timed {
        tell(say, "speed on a turn with wide ranges", tried(four::speed));
    }
    failed[2] += own();
    say("Preflop Lab, against the CPU:");
    for case in lab::Case::ALL {
        tell(say, case.name, tried(|| case.run()));
    }
    if timed {
        tell(say, "speed on a middle-sized game", tried(lab::speed));
    }
    failed[3] += own();

    say("engines:");
    for ((engine, _), own) in engines.into_iter().zip(failed) {
        let verdict = if shared + own == 0 { "PASS" } else { "FAIL" };
        say(&format!("  {engine}: {verdict}"));
    }
    match failures.get() {
        0 => say("RESULT: PASS"),
        n => say(&format!("RESULT: FAIL ({n} of the checks above)")),
    }
    failures.get() == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `st_warp` writes in waves of `width`.
    fn warp_words(width: u32) -> Vec<u32> {
        (0..128u32)
            .flat_map(|t| {
                let (lane, first) = (t % width, t / width * width);
                let up = |by| if lane >= by { t - by } else { t };
                let down = |by| if lane + by < width { t + by } else { t };
                let wave = first..first + width;
                let votes = wave.clone().all(|t| t >= 32) as u32
                    | (wave.clone().all(|t| t < 64 || t % 32 != 5) as u32) << 1;
                let number = [
                    up(1),
                    up(16),
                    down(1),
                    down(16),
                    t ^ 1,
                    t ^ 16,
                    first + 31,
                    first,
                ];
                [vec![width, lane], number.map(|t| t + 1).into(), vec![votes]].concat()
            })
            .collect()
    }

    #[test]
    fn waves_other_than_32_and_wrong_shuffles_are_refused() {
        let right = warp_words(32);
        assert_eq!(check_warp(&right), Ok(()));
        assert!(check_warp(&warp_words(64)).unwrap_err().contains("64"));
        // every word counts, in the first thread as in the last
        for thread in [0, 40, 127] {
            for word in 0..11 {
                let mut wrong = right.clone();
                wrong[11 * thread + word] += 1;
                let said = check_warp(&wrong).unwrap_err();
                assert!(word == 0 || said.contains(&format!("thread {thread} ")));
            }
        }
    }

    #[test]
    fn every_spot_of_the_check_builds_and_the_cpu_solves_it() {
        for case in Case::ALL.iter().chain([&Case::SELF_CHECK_SMALL]) {
            let mut solver = case
                .solver()
                .unwrap_or_else(|e| panic!("{}: {e}", case.name));
            (0..10).for_each(|_| solver.iterate());
            assert!(solver.exploitability().is_finite(), "{}", case.name);
            // the wide showdown path of the kernels is among them
            assert!(solver.spot.hands[0].len() > 32);
            assert_ne!(solver.spot.hands[0].len(), solver.spot.hands[1].len());
        }
    }

    /// With `KERNELS_TO=<folder>` they are written down there, for
    /// tools/hip/compile_kernels.sh.
    #[test]
    fn every_kernel_text_has_kernels() {
        let folder = std::env::var("KERNELS_TO").ok();
        for (name, text) in crate::hip::texts().unwrap() {
            assert!(text.contains("extern \"C\" __global__ "), "{name}");
            if let Some(folder) = &folder {
                let file = name.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
                std::fs::write(format!("{folder}/{file}.cu"), text).unwrap();
            }
        }
    }

    /// Any other check that fails keeps its own kernels off the card only.
    #[test]
    fn a_card_that_got_two_players_wrong_is_used_for_nothing() {
        use Kernels::*;
        let refused = |needed: Kernels, wrong: Kernels| {
            let said = |set| (set == wrong).then(|| Err("wrong".into()));
            against(&[needed], said).is_some()
        };
        for needed in Kernels::ALL {
            assert!(refused(needed, Basics) && refused(needed, Normal));
            for wrong in [Small, Three, ThreeSmall, Lab, LabStacks, LabNet, Four] {
                assert_eq!(refused(needed, wrong), needed == wrong);
            }
        }
    }

    #[test]
    fn versions_read_as_amd_writes_them() {
        assert_eq!(version(70_253_211), "7.2.53211");
        assert_eq!(version(60_443_483), "6.4.43483");
    }
}
