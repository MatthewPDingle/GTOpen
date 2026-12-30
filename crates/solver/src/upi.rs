//! A text interface for scripts: one command a line in, one reply out.
//!
//! The commands follow PioSOLVER's text interface (UPI), which study scripts
//! already use: describe a spot, build its tree, solve, read strategies, ranges
//! and EVs node by node, lock a node and solve again. `docs/upi.md` is the
//! manual, `COMMANDS` the list.
//!
//! `UpiSession` reads from any `BufRead` and writes to any `Write`, so a test
//! needs no terminal; `solve-cli upi` gives it stdin and stdout. A reply is
//! written in one piece and ends with a line of its own (`END`). A command
//! that fails answers `ERROR: <reason>` and changes nothing.
//!
//! `go` hands the tree to a thread of its own and gets it back when the solve
//! ends or is stopped. What is being solved is therefore out of reach of every
//! other command: there is no lock to wait for, and nothing half done to read.

use std::{
    any::Any,
    cell::Cell,
    io::{self, BufRead, Read, Seek, SeekFrom, Write},
    num::NonZero,
    panic::{catch_unwind, AssertUnwindSafe},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread::{available_parallelism, JoinHandle},
    time::{Duration, Instant},
};

use rayon::{current_num_threads, ThreadPool, ThreadPoolBuilder};
use serde::Deserialize;

use crate::{
    cards::*,
    cfr::{Algorithm, Solver},
    check_plan::CheckPlan,
    game::{Dealt, HandInfo, Spot, SpotConfig},
    multiway::{self, MwSolver, MwSpot, MwSpotConfig, MwTreeConfig},
    query::{HandEdit, HandView, LockMode, PathStep},
    range::Range,
    save::{is_small, known_magic, replace_file},
    store::Storage,
    sysmem,
    tree::{
        parse_sizes, validate_line, Action, BetSize, StreetSizing, TreeConfig, TreeLines,
        KIND_ACTION, KIND_CHANCE, MAX_LINES, MAX_LINE_STEPS, SENTINEL,
    },
};

const PLAYERS_2: [&str; 2] = ["OOP", "IP"];
const PLAYERS_3: [&str; 3] = ["OOP", "MID", "IP"];
const STREETS: [&str; 3] = ["flop", "turn", "river"];

const NO_TREE: &str = "there is no tree; call build_tree or load_tree first";
const RUNNING: &str = "solver is running; call stop or wait_for_solver first";
const ENDLESS: &str = "nothing would end this solve: set an accuracy above 0 or a limit";
const SPACES: &str = "a path with spaces needs quotes around it";

/// How far a bet in a node id may be off (`b33.33` for a third of 100).
const BET_SLACK: f64 = 0.005;

/// How far apart hands that mirror each other may play in `set_strategy` and
/// still be taken for the same. In 16 bits a solve leaves them 0.0003 apart at
/// worst (48 nodes with weights down to 0.003), more than `Solver::lock_node`
/// lets pass.
const MIRROR_SLACK: f32 = 0.01;

type Reply = Result<Vec<String>, Wrong>;
type Handler = fn(&mut UpiSession, &str) -> Reply;

/// Why a command was not carried out.
enum Wrong {
    /// Its arguments are not what it takes.
    Usage,
    Reason(String),
}

impl From<String> for Wrong {
    fn from(reason: String) -> Wrong {
        Wrong::Reason(reason)
    }
}

impl From<&str> for Wrong {
    fn from(reason: &str) -> Wrong {
        Wrong::Reason(reason.to_string())
    }
}

/// Every command: its name, its arguments, whether it may come while a solve
/// is running, and what carries it out. Those named `show_` and `calc_` print
/// what they were asked for; all others end their reply with `<name> ok!`.
#[rustfmt::skip]
const COMMANDS: &[(&str, &str, bool, Handler)] = &[
    ("is_ready", "", true, |_, _| Ok(vec![])),
    ("set_end_string", "<marker>", true, UpiSession::set_end_string),
    ("show_version", "", true, |_, _| Ok(vec![version()])),
    ("show_metadata", "", true, UpiSession::show_metadata),
    ("set_players", "<2|3>", false, UpiSession::set_players),
    ("set_board", "<cards>", false, UpiSession::set_board),
    ("set_pot", "<pot> | <oop> <ip> <dead>", false, UpiSession::set_pot),
    ("set_eff_stack", "<chips>", false, UpiSession::set_eff_stack),
    ("set_range", "<OOP|IP> <range or 1326 weights>", false, UpiSession::set_range),
    ("set_bet_sizes", "<OOP|IP> <flop|turn|river> <bet|raise|donk> <sizes or none>", false, UpiSession::set_bet_sizes),
    ("add_line", "<chips> [<chips> ...]", false, |s, args| s.line(args, false)),
    ("remove_line", "<chips> [<chips> ...]", false, |s, args| s.line(args, true)),
    ("clear_lines", "", false, |s, _| { s.settings.clear_lines(); Ok(vec![]) }),
    ("set_max_raises", "<n>", false, UpiSession::set_max_raises),
    ("set_allin_threshold", "<percent or fraction>", false, UpiSession::set_allin_threshold),
    ("set_rake", "<percent or fraction> <cap>", false, UpiSession::set_rake),
    ("set_algorithm", "<dcfr|cfr+|pcfr+>", false, UpiSession::set_algorithm),
    ("set_accuracy", "<percent of the pot>% | <chips>", false, UpiSession::set_accuracy),
    ("set_threads", "<n>", false, UpiSession::set_threads),
    ("set_storage", "<i16|f32>", false, UpiSession::set_storage),
    ("build_tree", "", false, UpiSession::build_tree),
    ("free_tree", "", false, UpiSession::free_tree),
    ("go", "[<n> [iterations|seconds|minutes]]", false, UpiSession::go),
    ("stop", "", true, UpiSession::stop),
    ("wait_for_solver", "", true, UpiSession::wait_for_solver),
    ("solve_sync", "[<n> [iterations|seconds|minutes]]", false, UpiSession::solve_sync),
    ("show_node", "<node>", false, UpiSession::show_node),
    ("show_children", "<node>", false, UpiSession::show_children),
    ("show_hand_order", "", true, |_, _| Ok(vec![hand_order()])),
    ("show_strategy", "<node>", false, UpiSession::show_strategy),
    ("show_range", "<OOP|IP> <node>", false, UpiSession::show_range),
    ("calc_ev", "<OOP|IP> <node>", false, UpiSession::calc_ev),
    ("calc_results", "", false, UpiSession::calc_results),
    ("lock_node", "<node> [<frequency of each action>]", false, UpiSession::lock_node),
    ("set_strategy", "<node> <frequencies, rows of 1326 or hands with frequencies>", false, UpiSession::set_strategy),
    ("unlock_node", "<node>", false, UpiSession::unlock_node),
    ("clear_locks", "", false, UpiSession::clear_locks),
    ("dump_tree", "<path> [small|full]", false, UpiSession::dump_tree),
    ("load_tree", "<path>", false, UpiSession::load_tree),
    ("exit", "", true, UpiSession::exit),
    ("quit", "", true, UpiSession::exit),
];

/// The name and the arguments of every command.
pub fn commands() -> impl Iterator<Item = (&'static str, &'static str)> {
    COMMANDS.iter().map(|c| (c.0, c.1))
}

/// What a session starts with.
#[derive(Debug, Clone, Copy)]
pub struct UpiOptions {
    pub storage: Storage,
    pub algo: Algorithm,
    /// Solve one of the runouts that suit symmetry makes alike.
    pub use_isomorphism: bool,
}

impl Default for UpiOptions {
    fn default() -> Self {
        UpiOptions {
            storage: Storage::Compressed,
            algo: Algorithm::Dcfr,
            use_isomorphism: true,
        }
    }
}

/// When a solve is accurate enough.
#[derive(Debug, Clone, Copy)]
enum Accuracy {
    /// Exploitability in percent of the pot.
    Percent(f64),
    Chips(f64),
}

/// Effective stack(s) for the next tree.
#[derive(Debug, Clone, Copy)]
enum Stacks {
    Uniform(f64),
    Each([f64; multiway::NP]),
}

impl Stacks {
    fn as_two(self) -> Result<f64, String> {
        match self {
            Stacks::Uniform(s) => Ok(s),
            Stacks::Each([a, b, c]) if a == b && b == c => Ok(a),
            Stacks::Each(_) => {
                Err("two players take one effective stack; call set_eff_stack <chips>".into())
            }
        }
    }

    fn as_three(self) -> [f64; multiway::NP] {
        match self {
            Stacks::Uniform(s) => [s; multiway::NP],
            Stacks::Each(s) => s,
        }
    }
}

/// What the next tree is built from and how it is solved.
/// Role slots keep `0 = OOP`, `1 = MID`, `2 = IP` across `set_players` toggles
/// so switching between two and three players never moves IP into MID.
struct Settings {
    players: usize,
    board: Option<Vec<Card>>,
    pot: Option<f64>,
    stacks: Option<Stacks>,
    ranges: [Option<String>; multiway::NP],
    sizing: [[StreetSizing; 3]; multiway::NP],
    lines: TreeLines,
    max_raises: Option<u8>,
    allin_threshold: f64,
    rake_pct: f64,
    rake_cap: f64,
    add_allin: bool,
    icm: Option<crate::icm::postflop::PostflopIcm>,
    side_gains: Option<crate::side_game::Gains>,
    seven_deuce: Option<crate::seven_deuce::SevenDeucePrize>,
    accuracy: Accuracy,
    storage: Storage,
    algo: Algorithm,
    use_isomorphism: bool,
}

impl Settings {
    fn new(options: UpiOptions) -> Self {
        let defaults = TreeConfig::default();
        Settings {
            players: 2,
            board: None,
            pot: None,
            stacks: None,
            ranges: [None, None, None],
            sizing: std::array::from_fn(|_| std::array::from_fn(|_| StreetSizing::default())),
            lines: TreeLines::default(),
            max_raises: None,
            allin_threshold: defaults.allin_threshold,
            rake_pct: defaults.rake_pct,
            rake_cap: defaults.rake_cap,
            add_allin: defaults.add_allin,
            icm: None,
            side_gains: None,
            seven_deuce: None,
            accuracy: Accuracy::Percent(0.3),
            storage: options.storage,
            algo: options.algo,
            use_isomorphism: options.use_isomorphism,
        }
    }

    fn effective_max_raises(&self) -> u8 {
        self.max_raises.unwrap_or(match self.players {
            3 => 2,
            _ => TreeConfig::default().max_raises,
        })
    }

    fn clear_lines(&mut self) {
        self.lines = TreeLines::default();
    }

    fn spot(&self) -> Result<SpotConfig, String> {
        let (Some(board), Some(starting_pot), Some(stacks), Some(oop), Some(ip)) = (
            &self.board,
            self.pot,
            self.stacks,
            &self.ranges[0],
            &self.ranges[2],
        ) else {
            let missing: Vec<&str> = [
                ("set_board", self.board.is_none()),
                ("set_pot", self.pot.is_none()),
                ("set_eff_stack", self.stacks.is_none()),
                ("set_range OOP", self.ranges[0].is_none()),
                ("set_range IP", self.ranges[2].is_none()),
            ]
            .into_iter()
            .filter_map(|(command, missing)| missing.then_some(command))
            .collect();
            return Err(format!("not set yet: {}", missing.join(", ")));
        };
        let effective_stack = stacks.as_two()?;
        let mut spot = SpotConfig {
            board: cards_to_string(board),
            range_oop: oop.clone(),
            range_ip: ip.clone(),
            tree: TreeConfig {
                starting_pot,
                effective_stack,
                rake_pct: self.rake_pct,
                rake_cap: self.rake_cap,
                oop: self.sizing[0].clone(),
                ip: self.sizing[2].clone(),
                allin_threshold: self.allin_threshold,
                add_allin: self.add_allin,
                max_raises: self.effective_max_raises(),
                icm: self.icm.clone(),
                side_gains: self.side_gains.clone(),
                seven_deuce: self.seven_deuce,
                // the shape of trees from before September 2026, not for new ones
                carry_aggressor_through_checks: None,
                single_action_rows: None,
                add_lines: Vec::new(),
                remove_lines: Vec::new(),
            },
        };
        spot.tree.set_lines(&self.lines)?;
        Ok(spot)
    }

    fn mw_spot(&self) -> Result<MwSpotConfig, String> {
        let (Some(board), Some(starting_pot), Some(stacks), [Some(oop), Some(mid), Some(ip)]) =
            (&self.board, self.pot, self.stacks, &self.ranges)
        else {
            let missing: Vec<&str> = [
                ("set_board", self.board.is_none()),
                ("set_pot", self.pot.is_none()),
                ("set_eff_stack", self.stacks.is_none()),
                ("set_range OOP", self.ranges[0].is_none()),
                ("set_range MID", self.ranges[1].is_none()),
                ("set_range IP", self.ranges[2].is_none()),
            ]
            .into_iter()
            .filter_map(|(command, missing)| missing.then_some(command))
            .collect();
            return Err(format!("not set yet: {}", missing.join(", ")));
        };
        let sizing = std::array::from_fn(|p| {
            std::array::from_fn(|s| StreetSizing {
                bet: self.sizing[p][s].bet.clone(),
                raise: self.sizing[p][s].raise.clone(),
                donk: Vec::new(),
            })
        });
        Ok(MwSpotConfig {
            board: cards_to_string(board),
            ranges: [oop.clone(), mid.clone(), ip.clone()],
            tree: MwTreeConfig {
                starting_pot,
                stacks: stacks.as_three(),
                rake_pct: self.rake_pct,
                rake_cap: self.rake_cap,
                sizing,
                allin_threshold: self.allin_threshold,
                add_allin: self.add_allin,
                max_raises: self.effective_max_raises(),
                icm: self.icm.clone(),
                side_gains: self.side_gains.clone(),
                old_unequal_stacks: None,
                old_chip_limit: None,
            },
            seats: None,
        })
    }

    /// Take over what a loaded two-player solve was built from.
    fn adopt_hu(&mut self, solver: &Solver) {
        let config = &solver.spot.config;
        // the app's text box may have put line breaks into a range
        let one_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        self.players = 2;
        self.board = Some(solver.spot.board.clone());
        self.pot = Some(config.tree.starting_pot);
        self.stacks = Some(Stacks::Uniform(config.tree.effective_stack));
        self.ranges = [
            Some(one_line(&config.range_oop)),
            None,
            Some(one_line(&config.range_ip)),
        ];
        self.sizing = [
            config.tree.oop.clone(),
            Default::default(),
            config.tree.ip.clone(),
        ];
        self.lines = config.tree.lines();
        self.max_raises = Some(config.tree.max_raises);
        self.allin_threshold = config.tree.allin_threshold;
        self.rake_pct = config.tree.rake_pct;
        self.rake_cap = config.tree.rake_cap;
        self.add_allin = config.tree.add_allin;
        self.icm = config.tree.icm.clone();
        self.side_gains = config.tree.side_gains.clone();
        self.seven_deuce = config.tree.seven_deuce;
        self.algo = solver.algo;
    }

    /// Take over what a loaded three-player solve was built from.
    fn adopt_mw(&mut self, solver: &MwSolver) {
        let config = &solver.spot.config;
        let one_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        let s = config.tree.stacks;
        self.players = 3;
        self.board = Some(solver.spot.board.clone());
        self.pot = Some(config.tree.starting_pot);
        self.stacks = Some(if s[0] == s[1] && s[1] == s[2] {
            Stacks::Uniform(s[0])
        } else {
            Stacks::Each(s)
        });
        self.ranges = std::array::from_fn(|p| Some(one_line(&config.ranges[p])));
        self.sizing = config.tree.sizing.clone();
        self.clear_lines();
        self.max_raises = Some(config.tree.max_raises);
        self.allin_threshold = config.tree.allin_threshold;
        self.rake_pct = config.tree.rake_pct;
        self.rake_cap = config.tree.rake_cap;
        self.add_allin = config.tree.add_allin;
        self.icm = config.tree.icm.clone();
        self.side_gains = config.tree.side_gains.clone();
        self.seven_deuce = None;
        self.algo = solver.algo;
    }

    /// The settings as the commands that make them.
    fn commands(&self) -> Vec<String> {
        // said for two players as well: the session it goes to may be set to three
        let mut out = vec![format!("set_players {}", self.players)];
        if let Some(board) = &self.board {
            out.push(format!("set_board {}", cards_to_string(board)));
        }
        if let Some(pot) = self.pot {
            out.push(format!("set_pot {pot}"));
        }
        if let Some(stacks) = self.stacks {
            match stacks {
                Stacks::Uniform(stack) => out.push(format!("set_eff_stack {stack}")),
                Stacks::Each([a, b, c]) if a == b && b == c => {
                    out.push(format!("set_eff_stack {a}"));
                }
                Stacks::Each([a, b, c]) => {
                    if self.players == 3 {
                        out.push(format!("set_eff_stack {a} {b} {c}"));
                    }
                }
            }
        }
        let slots: &[usize] = match self.players {
            3 => &[0, 1, 2],
            _ => &[0, 2],
        };
        for &slot in slots {
            if let Some(range) = &self.ranges[slot] {
                out.push(format!("set_range {} {range}", PLAYERS_3[slot]));
            }
        }
        // A line-only tree must also be line-only in a session that had sizes.
        let custom = !self.lines.add_lines.is_empty() || !self.lines.remove_lines.is_empty();
        for &slot in slots {
            let streets = &self.sizing[slot];
            for (s, sizing) in streets.iter().enumerate() {
                for (kind, sizes) in [
                    ("bet", &sizing.bet),
                    ("raise", &sizing.raise),
                    ("donk", &sizing.donk),
                ] {
                    if kind == "donk" && (self.players != 2 || !can_donk(slot, s)) {
                        continue;
                    }
                    let sizes = if sizes.is_empty() {
                        if !custom {
                            continue;
                        }
                        "none".to_string()
                    } else {
                        sizes.iter().map(size_text).collect::<Vec<_>>().join(" ")
                    };
                    out.push(format!(
                        "set_bet_sizes {} {} {kind} {sizes}",
                        PLAYERS_3[slot], STREETS[s],
                    ));
                }
            }
        }
        out.push(format!("set_max_raises {}", self.effective_max_raises()));
        if self.players == 2 {
            out.push("clear_lines".to_string());
            for (name, lines) in [
                ("add_line", &self.lines.add_lines),
                ("remove_line", &self.lines.remove_lines),
            ] {
                for line in lines {
                    let chips: Vec<_> = line.iter().map(f64::to_string).collect();
                    out.push(format!("{name} {}", chips.join(" ")));
                }
            }
        }
        out.push(format!("set_allin_threshold {}", self.allin_threshold));
        out.push(format!("set_rake {} {}", self.rake_pct, self.rake_cap));
        out.push(match self.accuracy {
            Accuracy::Percent(x) => format!("set_accuracy {x}%"),
            Accuracy::Chips(x) => format!("set_accuracy {x} chips"),
        });
        out.push(format!("set_algorithm {}", self.algo.name()));
        out.push(format!("set_storage {}", storage_name(self.storage)));
        out
    }
}

/// What ends a solve, whichever comes first.
struct Goal {
    /// Exploitability in percent of the pot; 0 for no such goal.
    percent: f64,
    rounds: Option<u32>,
    time: Option<Duration>,
}

impl Goal {
    fn is_endless(&self) -> bool {
        self.percent <= 0.0 && self.rounds.is_none() && self.time.is_none()
    }
}

/// Rounds the graphics card may queue between accuracy checks or syncs: more
/// would make `stop` slower to answer.
const QUEUED_ROUNDS: u32 = 10;

/// How often a GPU solve copies a full coherent checkpoint (regrets + strategy)
/// back to the CPU solver so a mid-solve card error can carry on from there.
const CHECKPOINT_EVERY: Duration = Duration::from_secs(10);

/// When a time limit has no more than this left, synchronize every round so
/// queued kernels do not run past the deadline.
const TIGHT_DEADLINE: Duration = Duration::from_millis(250);

/// Shortest time limit worth initializing the GPU for in auto mode.
#[cfg_attr(not(feature = "card"), allow(dead_code))]
const GPU_MIN_TIME: Duration = Duration::from_millis(250);

/// Explicit or automatic choice of whether a solve tries the GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "card"), allow(dead_code))]
enum GpuMode {
    Off,
    Auto,
    Force,
}

#[cfg_attr(not(feature = "card"), allow(dead_code))]
fn gpu_mode_from(val: Option<&str>) -> GpuMode {
    match val {
        Some("0") => GpuMode::Off,
        Some("1") => GpuMode::Force,
        _ => GpuMode::Auto,
    }
}

#[cfg(feature = "card")]
fn gpu_mode() -> GpuMode {
    gpu_mode_from(std::env::var("SOLVER_GPU").ok().as_deref())
}

/// Strategy entries visited in one round: `total`, less the runouts that suit
/// symmetry leaves out. `board` are the cards of the spot, `suit_perms` its
/// symmetries.
#[cfg_attr(not(feature = "card"), allow(dead_code))]
fn work_per_round(total: u64, board: &[Card], suit_perms: &[[u8; 4]]) -> u64 {
    // a runout stands for its kind if no swap that keeps the cards before it
    // makes it a lower card
    let solved = |dealt: &[Card], card: Card| {
        (suit_perms.iter())
            .filter(|swap| dealt.iter().all(|&c| permute_card(c, swap) == c))
            .all(|swap| permute_card(card, swap) >= card)
    };
    let cards: Vec<Card> = (0..NUM_CARDS as Card)
        .filter(|c| !board.contains(c))
        .collect();
    let next = |dealt: &[Card]| {
        let left = cards.iter().filter(|&&c| !dealt.contains(&c));
        left.filter(|&&c| solved(dealt, c)).count() as u64
    };
    let n = cards.len() as u64;
    let (walked, all) = match board.len() {
        3 => {
            let turns = cards.iter().filter(|&&t| solved(&[], t));
            (turns.map(|&t| next(&[t])).sum(), n * (n - 1))
        }
        4 => (next(&[]), n),
        _ => (1, 1),
    };
    (total as u128 * walked as u128 / all as u128) as u64
}

/// The least work that pays for the graphics card in auto mode, in strategy
/// entries: a round and the whole solve.
#[cfg_attr(not(feature = "card"), allow(dead_code))]
struct CardPays {
    round: u64,
    solve: u64,
}

/// Below ~500k walked entries (~2 MB compressed), cold CUDA setup and kernel
/// launch overhead make the CPU finish sooner (measured on RTX 5060 vs CPU:
/// river 4.8 ms CPU vs 25.6 ms warm / 216 ms cold GPU; ~800k-entry turn
/// 590 ms CPU vs 244 ms cold / 80 ms warm GPU).
#[cfg_attr(not(feature = "card"), allow(dead_code))]
const CARD_PAYS_2: CardPays = CardPays {
    round: 500_000,
    solve: 20_000_000,
};

/// Three players' showdowns take more work a hand, so the card pays off on
/// smaller trees, and with few hands too: over a flop a Tesla T4 took 0.6 of the
/// time of 8 threads with 20 hands each, 0.4 with 50 and 0.3 with 200.
#[cfg_attr(not(feature = "card"), allow(dead_code))]
const CARD_PAYS_3: CardPays = CardPays {
    round: 100_000,
    solve: 2_000_000,
};

/// Whether the graphics card is expected to beat the processor on this solve.
#[cfg_attr(not(feature = "card"), allow(dead_code))]
fn worth_gpu<S: HostSolver>(solver: &S, goal: &Goal) -> bool {
    let least = S::CARD_PAYS;
    // symmetry only takes work away: a small spot needs no counting of it
    let small = solver.entries() < least.round;
    if small || goal.time.is_some_and(|d| d < GPU_MIN_TIME) {
        return false;
    }
    let work = solver.work_per_round();
    let rounds = goal.rounds.map_or(100, u64::from);
    work >= least.round && work.saturating_mul(rounds) >= least.solve
}

#[cfg(feature = "card")]
fn manual_gpu_budget_bytes() -> Option<u64> {
    std::env::var("SOLVER_GPU_BUDGET_MB")
        .ok()
        .or_else(|| std::env::var("SOLVER_GPU_MEM_MB").ok())
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|&mb| mb > 0)
        .and_then(|mb| mb.checked_mul(1_000_000))
}

#[cfg(feature = "card")]
fn gpu_budget_bytes(free_mb: u64, total_mb: u64) -> u64 {
    manual_gpu_budget_bytes()
        .unwrap_or_else(|| free_mb.saturating_sub(1024).min(total_mb * 88 / 100) * 1_000_000)
}

/// Result of attempting to offload a solve to the graphics card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(feature = "card"), allow(dead_code))]
enum Offload {
    /// Finished, stopped, or reached deadline; do not run the CPU loop.
    Done,
    /// Unavailable, did not fit, or failed mid-solve; CPU carries on from
    /// what `solver` holds.
    Fallback,
}

/// What a solve needs of the solver, for two players or three.
trait HostSolver: Sized {
    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    const CARD_PAYS: CardPays;
    fn iteration(&self) -> u32;
    fn iterate(&mut self);
    /// How much a player can win on average by playing perfectly, in chips.
    fn gap(&self) -> f64;
    /// After a change of locks the averages answer the game before it
    /// (`warm.rs`): start them anew.
    fn follow_locks(&mut self);
    /// Strategy entries of the whole tree.
    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    fn entries(&self) -> u64;
    /// Those visited in one round.
    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    fn work_per_round(&self) -> u64;
    /// Solve on the graphics card.
    #[cfg(feature = "card")]
    #[allow(clippy::too_many_arguments)]
    fn solve_on_card(
        &mut self,
        gap: &mut Option<f64>,
        goal: &Goal,
        pot: f64,
        last: u32,
        deadline: &Cell<Option<Instant>>,
        checks: &mut CheckPlan,
        asked: &impl Fn() -> bool,
        stopped: &impl Fn() -> bool,
    ) -> Offload;
}

/// The mean of what each player could win.
fn mean_gap(gaps: [f64; multiway::NP]) -> f64 {
    gaps.iter().sum::<f64>() / multiway::NP as f64
}

macro_rules! host_solver {
    ($solver:ty, $pays:expr, $gap:expr, $card:path) => {
        impl HostSolver for $solver {
            const CARD_PAYS: CardPays = $pays;
            fn iteration(&self) -> u32 {
                self.iteration
            }
            fn iterate(&mut self) {
                <$solver>::iterate(self);
            }
            fn gap(&self) -> f64 {
                let gap: fn(&$solver) -> f64 = $gap;
                gap(self)
            }
            fn follow_locks(&mut self) {
                if self.locks_moved() {
                    self.restart_after_locks(self.iteration);
                }
            }
            fn entries(&self) -> u64 {
                self.spot.tree.data_size.iter().sum()
            }
            fn work_per_round(&self) -> u64 {
                let swaps: &[_] = match self.use_isomorphism {
                    true => &self.spot.suit_perms,
                    false => &[],
                };
                work_per_round(self.entries(), &self.spot.board, swaps)
            }
            #[cfg(feature = "card")]
            fn solve_on_card(
                &mut self,
                gap: &mut Option<f64>,
                goal: &Goal,
                pot: f64,
                last: u32,
                deadline: &Cell<Option<Instant>>,
                checks: &mut CheckPlan,
                asked: &impl Fn() -> bool,
                stopped: &impl Fn() -> bool,
            ) -> Offload {
                $card(self, gap, goal, pot, last, deadline, checks, asked, stopped)
            }
        }
    };
}
host_solver!(Solver, CARD_PAYS_2, |s| s.exploitability(), try_gpu_hu);
host_solver!(
    MwSolver,
    CARD_PAYS_3,
    |s| mean_gap(s.exploitability().1),
    try_gpu_mw
);

/// Minimal interface of a GPU solve loop, factored so failure recovery is
/// testable without a card.
#[cfg_attr(not(feature = "card"), allow(dead_code))]
trait OffloadDevice<S> {
    fn iteration(&self) -> u32;
    fn iterate(&mut self) -> Result<(), String>;
    fn exploitability(&mut self, solver: &S) -> Result<f64, String>;
    fn synchronize(&self) -> Result<(), String>;
    fn sync_to_cpu(&mut self, solver: &mut S) -> Result<(), String>;
}

#[cfg(feature = "card")]
impl OffloadDevice<Solver> for crate::gpu::GpuSolver {
    fn iteration(&self) -> u32 {
        self.iteration
    }
    fn iterate(&mut self) -> Result<(), String> {
        crate::gpu::GpuSolver::iterate(self)
    }
    fn exploitability(&mut self, solver: &Solver) -> Result<f64, String> {
        crate::gpu::GpuSolver::exploitability(self, solver)
    }
    fn synchronize(&self) -> Result<(), String> {
        crate::gpu::GpuSolver::synchronize(self)
    }
    fn sync_to_cpu(&mut self, solver: &mut Solver) -> Result<(), String> {
        crate::gpu::GpuSolver::sync_to_cpu(self, solver)
    }
}

#[cfg(feature = "card")]
impl OffloadDevice<MwSolver> for crate::multiway::gpu::MwGpuSolver {
    fn iteration(&self) -> u32 {
        self.iteration
    }
    fn iterate(&mut self) -> Result<(), String> {
        crate::multiway::gpu::MwGpuSolver::iterate(self)
    }
    fn exploitability(&mut self, _solver: &MwSolver) -> Result<f64, String> {
        Ok(mean_gap(
            crate::multiway::gpu::MwGpuSolver::exploitability(self)?.1,
        ))
    }
    fn synchronize(&self) -> Result<(), String> {
        crate::multiway::gpu::MwGpuSolver::synchronize(self)
    }
    fn sync_to_cpu(&mut self, solver: &mut MwSolver) -> Result<(), String> {
        crate::multiway::gpu::MwGpuSolver::sync_to_cpu(self, solver)
    }
}

/// Drive an offloaded solve loop until `last`, `goal.percent`, `deadline` or
/// `stop`, periodically copying a full coherent checkpoint back to `solver`.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(feature = "card"), allow(dead_code))]
fn run_offload<S: HostSolver>(
    device: &mut impl OffloadDevice<S>,
    solver: &mut S,
    gap: &mut Option<f64>,
    pot: f64,
    goal: &Goal,
    last: u32,
    deadline: Option<Instant>,
    checks: &mut CheckPlan,
    stopped: &impl Fn() -> bool,
) -> Result<(), String> {
    let start_it = device.iteration();
    let mut synced_at = start_it;
    let mut last_sync = Instant::now();
    let mut queued = 0u32;
    while device.iteration() < last && !stopped() {
        device.iterate()?;
        *gap = None;
        queued += 1;
        let it = device.iteration();
        let at_last = it >= last;
        if goal.percent > 0.0 && checks.due(it) {
            let e = device.exploitability(solver)?;
            *gap = Some(e);
            queued = 0;
            let percent = e / pot * 100.0;
            if percent <= goal.percent {
                break;
            }
            checks.measured(it, percent);
        } else if queued >= QUEUED_ROUNDS
            || (!at_last
                && deadline.is_some_and(|end| {
                    end.saturating_duration_since(Instant::now()) <= TIGHT_DEADLINE
                }))
        {
            device.synchronize()?;
            queued = 0;
        }
        if !at_last && last_sync.elapsed() >= CHECKPOINT_EVERY {
            device.sync_to_cpu(solver)?;
            synced_at = it;
            last_sync = Instant::now();
            queued = 0;
        }
    }
    if device.iteration() > start_it {
        if gap.is_none() {
            *gap = Some(device.exploitability(solver)?);
        }
        if device.iteration() > synced_at {
            device.sync_to_cpu(solver)?;
        }
    }
    Ok(())
}

/// Run `device` and, on any mid-solve error, let the CPU carry on from what
/// `solver` holds: the last checkpoint, never a round the device left half
/// done. If the copy of a checkpoint itself broke off, some arrays are newer
/// than the others (`GpuSolver::sync_to_cpu`). The CPU solves on from that as
/// from any start, and `gap` is forgotten, so that the accuracy a script gets
/// is measured on what it holds.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(not(feature = "card"), allow(dead_code))]
fn run_offload_or_fallback<S: HostSolver>(
    device: &mut impl OffloadDevice<S>,
    solver: &mut S,
    gap: &mut Option<f64>,
    pot: f64,
    goal: &Goal,
    last: u32,
    deadline: Option<Instant>,
    checks: &mut CheckPlan,
    stopped: &impl Fn() -> bool,
) -> Offload {
    let solved = run_offload(
        device, solver, gap, pot, goal, last, deadline, checks, stopped,
    );
    let Err(why) = solved else {
        return Offload::Done;
    };
    eprintln!("  the graphics card failed, going on with the processor: {why}");
    *gap = None;
    *checks = CheckPlan::postflop(solver.iteration(), goal.percent);
    Offload::Fallback
}

/// Two- or three-player solver inside the session.
enum Engine {
    Hu(Solver),
    Mw(MwSolver),
}

/// The same for a solver of two players and of three.
macro_rules! either {
    ($engine:expr, $solver:ident => $what:expr) => {
        match $engine {
            Engine::Hu($solver) => $what,
            Engine::Mw($solver) => $what,
        }
    };
}

impl Engine {
    fn num_players(&self) -> usize {
        match self {
            Engine::Hu(_) => 2,
            Engine::Mw(_) => multiway::NP,
        }
    }

    fn pot(&self) -> f64 {
        either!(self, s => s.spot.tree.config.starting_pot)
    }

    // Two line bets a millionth apart can round to the same six-place id.
    fn put_text(&self, chips: f64) -> String {
        if matches!(self, Engine::Hu(s) if s.spot.tree.config.has_lines()) {
            let text = format!("{:.9}", chips + 0.0);
            let trimmed = text.trim_end_matches('0').trim_end_matches('.');
            if trimmed == "-0" {
                "0".to_string()
            } else {
                trimmed.to_string()
            }
        } else {
            round(chips).to_string()
        }
    }

    fn iteration(&self) -> u32 {
        either!(self, s => s.iteration)
    }

    fn arena_bytes(&self) -> u64 {
        either!(self, s => s.arena_bytes())
    }

    fn nodes_len(&self) -> usize {
        either!(self, s => s.spot.tree.nodes.len())
    }

    fn locks_len(&self) -> usize {
        either!(self, s => s.locks.len())
    }

    fn board(&self) -> &[Card] {
        either!(self, s => &s.spot.board)
    }

    fn use_isomorphism(&self) -> bool {
        either!(self, s => s.use_isomorphism)
    }

    fn ensure_symmetric(&mut self) {
        either!(self, s => s.ensure_symmetric())
    }

    fn exploitability(&self) -> f64 {
        either!(self, s => s.gap())
    }
}

/// The tree in hand.
struct Game {
    engine: Engine,
    /// Its exploitability in chips, if measured since the play last changed.
    gap: Option<f64>,
}

impl Game {
    fn pot(&self) -> f64 {
        self.engine.pot()
    }

    fn solve(&mut self, goal: &Goal, stop: &AtomicBool) {
        let pot = self.pot();
        either!(&mut self.engine, s => solve(s, &mut self.gap, goal, pot, stop))
    }

    /// How far the solve is.
    fn progress(&mut self) -> Vec<String> {
        let gap = *(self.gap).get_or_insert_with(|| self.engine.exploitability());
        vec![
            format!("iteration: {}", self.engine.iteration()),
            format!("exploit_chips: {gap}"),
            format!("exploit_pct: {}", gap / self.pot() * 100.0),
        ]
    }

    fn size(&self) -> Vec<String> {
        vec![
            format!("nodes: {}", self.engine.nodes_len()),
            format!("arena_mb: {:.3}", self.engine.arena_bytes() as f64 / 1e6),
        ]
    }
}

fn solve<S: HostSolver>(
    solver: &mut S,
    gap: &mut Option<f64>,
    goal: &Goal,
    pot: f64,
    stop: &AtomicBool,
) {
    solver.follow_locks();
    let deadline = Cell::new(goal.time.and_then(|t| Instant::now().checked_add(t)));
    let last = (goal.rounds).map_or(u32::MAX, |n| solver.iteration().saturating_add(n));
    let mut checks = CheckPlan::postflop(solver.iteration(), goal.percent);
    let asked = || stop.load(Ordering::Relaxed);
    let stopped = || asked() || deadline.get().is_some_and(|end| Instant::now() >= end);
    if solver.iteration() >= last || stopped() {
        return;
    }
    #[cfg(feature = "card")]
    if solver.solve_on_card(
        gap,
        goal,
        pot,
        last,
        &deadline,
        &mut checks,
        &asked,
        &stopped,
    ) == Offload::Done
    {
        return;
    }
    solve_cpu(solver, gap, goal, pot, last, &mut checks, &stopped);
}

/// `asked`: `stop` was called; `stopped`: that, or the time is up.
#[cfg(feature = "card")]
#[allow(clippy::too_many_arguments)]
fn try_gpu_hu(
    solver: &mut Solver,
    gap: &mut Option<f64>,
    goal: &Goal,
    pot: f64,
    last: u32,
    deadline: &Cell<Option<Instant>>,
    checks: &mut CheckPlan,
    asked: &impl Fn() -> bool,
    stopped: &impl Fn() -> bool,
) -> Offload {
    if solver.algo == Algorithm::PcfrPlus {
        return Offload::Fallback;
    }
    match gpu_mode() {
        GpuMode::Off => return Offload::Fallback,
        GpuMode::Auto if !worth_gpu(solver, goal) => return Offload::Fallback,
        GpuMode::Auto | GpuMode::Force => {}
    }
    // A short timed solve can otherwise spend all its time getting the card
    // ready, especially when it has to compile the programs for the first time.
    let start_clock = || deadline.set(goal.time.and_then(|t| Instant::now().checked_add(t)));
    // Check for a usable card before waiting on another process's turn.
    if crate::gpu::vram_info_mb().is_none() {
        start_clock();
        return Offload::Fallback;
    }
    // `_turn` comes first so `gpu` drops (and frees VRAM) before the turn ends.
    let Some(_turn) = crate::gpu_turn::take_until(asked) else {
        return Offload::Done;
    };
    // (an AMD card shows first that it computes what the processor does)
    if let Some(why) = crate::device::refused() {
        eprintln!("  solving on the processor, not the graphics card: {why}");
        start_clock();
        return Offload::Fallback;
    }
    if asked() {
        return Offload::Done;
    }
    let Some((free_mb, total_mb)) = crate::gpu::vram_info_mb() else {
        start_clock();
        return Offload::Fallback;
    };
    let budget = gpu_budget_bytes(free_mb, total_mb);
    let gpu = crate::gpu::GpuSolver::new_auto(solver, budget);
    start_clock();
    let mut gpu = match gpu {
        Ok(gpu) => gpu,
        Err(why) => {
            eprintln!("  solving on the processor, not the graphics card: {why}");
            return Offload::Fallback;
        }
    };
    if stopped() {
        return Offload::Done;
    }
    run_offload_or_fallback(
        &mut gpu,
        solver,
        gap,
        pot,
        goal,
        last,
        deadline.get(),
        checks,
        stopped,
    )
}

#[cfg(feature = "card")]
#[allow(clippy::too_many_arguments)]
fn try_gpu_mw(
    solver: &mut MwSolver,
    gap: &mut Option<f64>,
    goal: &Goal,
    pot: f64,
    last: u32,
    deadline: &Cell<Option<Instant>>,
    checks: &mut CheckPlan,
    asked: &impl Fn() -> bool,
    stopped: &impl Fn() -> bool,
) -> Offload {
    match gpu_mode() {
        GpuMode::Off => return Offload::Fallback,
        GpuMode::Auto if !worth_gpu(solver, goal) => return Offload::Fallback,
        GpuMode::Auto | GpuMode::Force => {}
    }
    if crate::gpu::vram_info_mb().is_none() {
        return Offload::Fallback;
    }
    let waiting = Instant::now();
    let Some(_turn) = crate::gpu_turn::take_until(asked) else {
        return Offload::Done;
    };
    // Verify the three-player AMD kernels before advancing the solve deadline,
    // so first-run card verification never consumes a `go <n> seconds` budget.
    let refused = crate::device::refused_three();
    deadline.set((deadline.get()).and_then(|end| end.checked_add(waiting.elapsed())));
    if let Some(why) = refused {
        eprintln!("  solving on the processor, not the graphics card: {why}");
        return Offload::Fallback;
    }
    if stopped() {
        return Offload::Done;
    }
    let opts = crate::multiway::gpu::MwGpuOptions {
        storage: Some(solver.storage),
        // Leave `budget_bytes: None` when no manual env override is set so
        // `MwGpuSolver` preserves `left_by_others` headroom on Windows AMD.
        budget_bytes: manual_gpu_budget_bytes(),
        no_isomorphism: !solver.use_isomorphism,
        // as in the app: a tree the card has no room for otherwise
        small: crate::multiway::gpu::SmallNumbers::ToFit,
        ..Default::default()
    };
    let mut gpu = match crate::multiway::gpu::MwGpuSolver::from_solver_with(solver, &opts) {
        Ok(gpu) => gpu,
        Err(why) => {
            eprintln!("  solving on the processor, not the graphics card: {why}");
            return Offload::Fallback;
        }
    };
    if stopped() {
        return Offload::Done;
    }
    run_offload_or_fallback(
        &mut gpu,
        solver,
        gap,
        pot,
        goal,
        last,
        deadline.get(),
        checks,
        stopped,
    )
}

fn solve_cpu<S: HostSolver>(
    solver: &mut S,
    gap: &mut Option<f64>,
    goal: &Goal,
    pot: f64,
    last: u32,
    checks: &mut CheckPlan,
    stopped: &impl Fn() -> bool,
) {
    while solver.iteration() < last && !stopped() {
        solver.iterate();
        *gap = None;
        let round = solver.iteration();
        if goal.percent > 0.0 && checks.due(round) {
            let e = solver.gap();
            *gap = Some(e);
            let percent = e / pot * 100.0;
            if percent <= goal.percent {
                break;
            }
            checks.measured(round, percent);
        }
    }
}

/// A solve under way.
struct Run {
    worker: JoinHandle<Game>,
    stop: Arc<AtomicBool>,
    /// Only `stop` ends it.
    endless: bool,
}

/// A conversation with a script: its settings, its tree and its solve.
pub struct UpiSession {
    settings: Settings,
    /// The tree, unless there is none or `run` has it.
    game: Option<Game>,
    run: Option<Run>,
    /// Why there is no tree although one was built: its solve crashed.
    lost: Option<String>,
    /// The threads the script asked for; none for the program's own.
    pool: Option<Arc<ThreadPool>>,
    end: String,
    over: bool,
}

impl UpiSession {
    pub fn new(options: UpiOptions) -> UpiSession {
        UpiSession {
            settings: Settings::new(options),
            game: None,
            run: None,
            lost: None,
            pool: None,
            end: "END".to_string(),
            over: false,
        }
    }

    /// Answer `input` line by line until it ends or says `exit`. A solve that
    /// is still running then is stopped.
    pub fn run(&mut self, mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
        let mut line = Vec::new();
        let res = (|| -> io::Result<()> {
            while !self.over {
                line.clear();
                if input.read_until(b'\n', &mut line)? == 0 {
                    break;
                }
                // not `lines()`: that ends the session at the first stray byte
                self.execute(&String::from_utf8_lossy(&line), &mut output)?;
            }
            Ok(())
        })();
        self.halt();
        res
    }

    /// Answer one line; blank lines and `#` comments get no answer. False once
    /// the session is over.
    pub fn execute(&mut self, line: &str, output: &mut impl Write) -> io::Result<bool> {
        // some editors and shells start a text with a byte order mark
        let line = line.trim_start_matches('\u{feff}').trim();
        if !line.is_empty() && !line.starts_with('#') {
            let (name, args) = cut(line);
            let mut reply = match self.answer(name, args) {
                Ok(lines) => lines,
                Err(reason) => vec![format!("ERROR: {}", reason.replace(['\r', '\n'], " "))],
            };
            reply.push(self.end.clone());
            output.write_all((reply.join("\n") + "\n").as_bytes())?;
            output.flush()?;
        }
        Ok(!self.over)
    }

    fn answer(&mut self, name: &str, args: &str) -> Result<Vec<String>, String> {
        let known = (COMMANDS.iter()).find(|c| c.0.eq_ignore_ascii_case(name));
        let Some(&(name, usage, while_running, handler)) = known else {
            return Err(format!("unknown command {name:?}"));
        };
        // a solve that ended by itself gives the tree back
        if self.run.as_ref().is_some_and(|r| r.worker.is_finished()) {
            self.join();
        }
        if self.run.is_some() && !while_running {
            return Err(RUNNING.to_string());
        }
        let reply = match usage.is_empty() && !args.is_empty() {
            true => Ok(Err(Wrong::Usage)),
            false => catch_unwind(AssertUnwindSafe(|| handler(self, args))),
        };
        match reply {
            Ok(Ok(mut lines)) => {
                if !name.starts_with("show_") && !name.starts_with("calc_") {
                    lines.push(format!("{name} ok!"));
                }
                Ok(lines)
            }
            Ok(Err(Wrong::Usage)) => Err(format!("usage: {name} {usage}").trim_end().to_string()),
            Ok(Err(Wrong::Reason(reason))) => Err(reason),
            Err(panic) => Err(format!("internal error: {}", panic_text(&*panic))),
        }
    }

    // -- the session -------------------------------------------------------

    fn set_end_string(&mut self, args: &str) -> Reply {
        if args.is_empty() {
            return Err(Wrong::Usage);
        }
        self.end = args.to_string();
        Ok(vec![])
    }

    /// The settings as commands, which build the same tree again, and as
    /// comments what no command can set.
    fn show_metadata(&mut self, _: &str) -> Reply {
        let mut out = vec![format!("# {}", version())];
        out.push(match (&self.run, &self.game) {
            (Some(_), _) => "# solving".to_string(),
            (None, None) => format!("# {}", self.lost.as_deref().unwrap_or("no tree")),
            (None, Some(game)) => format!(
                "# tree: {}, {}, iteration: {}, locks: {}",
                cards_to_string(game.engine.board()),
                game.size().join(", "),
                game.engine.iteration(),
                game.engine.locks_len()
            ),
        });
        for (there, what) in [
            (self.settings.icm.is_some(), "tournament prizes"),
            (self.settings.side_gains.is_some(), "a side game"),
            (
                self.settings.players == 2 && self.settings.seven_deuce.is_some(),
                "the seven-deuce prize",
            ),
            (self.settings.add_allin, "all-in beside every bet and raise"),
        ] {
            if there {
                out.push(format!("# from the loaded save: {what}"));
            }
        }
        let old_tree = self.game.as_ref().is_some_and(|game| match &game.engine {
            Engine::Hu(s) => {
                let tree = &s.spot.config.tree;
                [tree.carry_aggressor_through_checks, tree.single_action_rows].contains(&Some(true))
            }
            Engine::Mw(s) => {
                let tree = &s.spot.config.tree;
                [tree.old_unequal_stacks, tree.old_chip_limit].contains(&Some(true))
            }
        });
        if old_tree {
            out.push("# from an older version: build_tree may make another tree".to_string());
        }
        let iso_off = !self.settings.use_isomorphism
            || self
                .game
                .as_ref()
                .is_some_and(|g| !g.engine.use_isomorphism());
        if iso_off {
            out.push("# suit isomorphism: off".to_string());
        }
        out.extend(self.settings.commands());
        if let Some(pool) = &self.pool {
            out.push(format!("set_threads {}", pool.current_num_threads()));
        }
        Ok(out)
    }

    fn exit(&mut self, _: &str) -> Reply {
        self.halt();
        self.over = true;
        Ok(vec![])
    }

    // -- the spot ----------------------------------------------------------

    fn set_players(&mut self, args: &str) -> Reply {
        let n = match args.trim() {
            "2" => 2,
            "3" => 3,
            _ => return Err(Wrong::Usage),
        };
        if self.settings.players != n {
            self.settings.players = n;
            self.settings.clear_lines();
            // Save-only rules (payouts, side games, 7-2) are shaped for one
            // player count and do not transfer across 2 <-> 3 switches.
            self.settings.icm = None;
            self.settings.side_gains = None;
            self.settings.seven_deuce = None;
        }
        Ok(vec![])
    }

    fn set_board(&mut self, args: &str) -> Reply {
        let cards = parse_cards(unquoted(args))?;
        if !(3..=5).contains(&cards.len()) {
            return Err(format!("a board has 3 to 5 cards, not {}", cards.len()).into());
        }
        self.settings.board = Some(cards);
        Ok(vec![])
    }

    /// A tree starts with nobody facing a bet: what the players have put in is
    /// pot like the dead money, also when one put in more. The reply says so.
    fn set_pot(&mut self, args: &str) -> Reply {
        let pot = match (self.settings.players, &chips(args)?[..]) {
            (_, [pot]) => *pot,
            (2, [oop, ip, dead]) => round(oop + ip + dead),
            (3, [oop, mid, ip, dead]) => round(oop + mid + ip + dead),
            (3, _) => return Err("usage: set_pot <pot> | <oop> <mid> <ip> <dead>".into()),
            _ => return Err(Wrong::Usage),
        };
        self.settings.pot = Some(above_zero(pot, "the pot")?);
        Ok(vec![format!("pot: {pot}")])
    }

    fn set_eff_stack(&mut self, args: &str) -> Reply {
        let vals = chips(args)?;
        let stacks = match (self.settings.players, &vals[..]) {
            (_, [stack]) => Stacks::Uniform(above_zero(*stack, "the stack")?),
            (3, [a, b, c]) => Stacks::Each([
                above_zero(*a, "OOP's stack")?,
                above_zero(*b, "MID's stack")?,
                above_zero(*c, "IP's stack")?,
            ]),
            (2, [_, _, _]) => {
                return Err("three stacks require three players; call set_players 3 first".into())
            }
            (3, _) => return Err("usage: set_eff_stack <chips> | <oop> <mid> <ip>".into()),
            _ => return Err(Wrong::Usage),
        };
        self.settings.stacks = Some(stacks);
        Ok(vec![])
    }

    fn set_range(&mut self, args: &str) -> Reply {
        let (who, range) = cut(args);
        let slot = role_slot(
            who,
            self.settings.players,
            "set_range <OOP|MID|IP> <range or 1326 weights>",
        )?;
        self.settings.ranges[slot] = Some(range_text(unquoted(range))?);
        Ok(vec![])
    }

    fn set_bet_sizes(&mut self, args: &str) -> Reply {
        let words: Vec<String> = (args.split([' ', '\t', ',', ';']))
            .filter(|w| !w.is_empty())
            .map(str::to_ascii_lowercase)
            .collect();
        let usage3 =
            "usage: set_bet_sizes <OOP|MID|IP> <flop|turn|river> <bet|raise> <sizes or none>";
        let bad_usage = || -> Wrong {
            if self.settings.players == 3 {
                Wrong::Reason(usage3.to_string())
            } else {
                Wrong::Usage
            }
        };
        let [who, street, kind, sizes @ ..] = &words[..] else {
            return Err(bad_usage());
        };
        let slot = role_slot(who, self.settings.players, &usage3["usage: ".len()..])?;
        let s = (STREETS.iter().position(|name| name == street)).ok_or_else(bad_usage)?;
        if sizes.is_empty() || !["bet", "raise", "donk"].contains(&kind.as_str()) {
            return Err(bad_usage());
        }
        if kind == "donk" {
            if self.settings.players == 3 {
                return Err("in three-player trees every player leads with bet, not donk".into());
            }
            if !can_donk(slot, s) {
                return Err("only OOP can donk, on the turn and the river".into());
            }
        }
        let sizes = match sizes {
            [none] if none == "none" => Vec::new(),
            // sizes are in percent of the pot, with at most one trailing '%'
            _ => {
                let mut cleaned = Vec::with_capacity(sizes.len());
                for token in sizes {
                    if let Some(num) = token.strip_suffix('%') {
                        if num.is_empty() || number(num).is_err() {
                            return Err(format!("invalid bet size {token:?}").into());
                        }
                        cleaned.push(num.to_string());
                    } else if token.contains('%') {
                        return Err(format!("invalid bet size {token:?}").into());
                    } else {
                        cleaned.push(token.clone());
                    }
                }
                let parsed = parse_sizes(&cleaned.join(" "))?;
                if parsed.is_empty() {
                    return Err(bad_usage());
                }
                if kind != "raise" && parsed.iter().any(|s| matches!(s, BetSize::PrevMult(_))) {
                    return Err("multiplier sizes (like 2x) are only for raises".into());
                }
                parsed
            }
        };
        let sizing = &mut self.settings.sizing[slot][s];
        match kind.as_str() {
            "bet" => sizing.bet = sizes,
            "raise" => sizing.raise = sizes,
            _ => sizing.donk = sizes,
        }
        Ok(vec![])
    }

    fn line(&mut self, args: &str, remove: bool) -> Reply {
        let settings = &mut self.settings;
        if settings.players != 2 {
            return Err(
                "add_line and remove_line are for two players only. Use set_bet_sizes for three"
                    .into(),
            );
        }
        if args.is_empty() {
            return Err(Wrong::Usage);
        }
        if settings.lines.add_lines.len() + settings.lines.remove_lines.len() >= MAX_LINES {
            return Err(format!("a tree takes at most {MAX_LINES} lines").into());
        }
        if args.split_whitespace().nth(MAX_LINE_STEPS).is_some() {
            return Err(format!("a line takes at most {MAX_LINE_STEPS} chip amounts").into());
        }
        let line = chips(args)?;
        let first = settings.board.as_ref().map_or(0, |b| b.len() as u8 - 3);
        let stack = settings.stacks.map(Stacks::as_two).transpose()?;
        validate_line(&line, remove, first, stack, settings.effective_max_raises())?;
        if remove {
            settings.lines.remove_lines.push(line);
        } else {
            settings.lines.add_lines.push(line);
        }
        Ok(vec![])
    }

    fn set_max_raises(&mut self, args: &str) -> Reply {
        let raises = args.parse::<u8>();
        self.settings.max_raises =
            Some(raises.map_err(|_| format!("a street has 0 to 255 raises, not {args:?}"))?);
        Ok(vec![])
    }

    fn set_allin_threshold(&mut self, args: &str) -> Reply {
        let x = share(args)?;
        if !(x > 0.0 && x <= 1.0) {
            return Err("the all-in threshold is above 0% and at most 100% of the stack".into());
        }
        self.settings.allin_threshold = x;
        Ok(vec![format!("allin_threshold_pct: {}", round(x * 100.0))])
    }

    fn set_rake(&mut self, args: &str) -> Reply {
        let (rake, cap) = cut(args);
        let [cap] = chips(cap)?[..] else {
            return Err(Wrong::Usage);
        };
        let rake = share(rake)?;
        if !(0.0..1.0).contains(&rake) {
            return Err("the rake is 0% to below 100% of the pot; 1% needs its % sign".into());
        }
        self.settings.rake_pct = rake;
        self.settings.rake_cap = cap;
        let cap = (cap > 0.0).then(|| cap.to_string());
        Ok(vec![
            format!("rake_pct: {}", round(rake * 100.0)),
            format!("rake_cap: {}", cap.as_deref().unwrap_or("none")),
        ])
    }

    fn set_algorithm(&mut self, args: &str) -> Reply {
        self.settings.algo = Algorithm::parse(args)?;
        Ok(vec![])
    }

    fn set_accuracy(&mut self, args: &str) -> Reply {
        let text = args.to_ascii_lowercase();
        let (number, percent) = match text.strip_suffix('%') {
            Some(number) => (number, true),
            None => (text.strip_suffix("chips").unwrap_or(&text), false),
        };
        let [x] = chips(number)?[..] else {
            return Err(Wrong::Usage);
        };
        let (accuracy, unit) = match percent {
            true => (Accuracy::Percent(x), "pct"),
            false => (Accuracy::Chips(x), "chips"),
        };
        self.settings.accuracy = accuracy;
        Ok(vec![format!("accuracy_{unit}: {x}")])
    }

    /// Threads the processor cannot run at once only get in each other's way: on
    /// 4 processors 512 of them took fifty times as long as 4. So no more are
    /// taken than it can, and the reply says how many there are.
    fn set_threads(&mut self, args: &str) -> Reply {
        let asked = args.parse::<usize>();
        let asked = asked.map_err(|_| format!("{args:?} is not a number of threads"))?;
        let most = available_parallelism().map_or_else(|_| current_num_threads(), NonZero::get);
        self.pool = match asked.min(most) {
            0 => None,
            n => {
                let pool = ThreadPoolBuilder::new().num_threads(n).build();
                Some(Arc::new(pool.map_err(|e| e.to_string())?))
            }
        };
        let threads = on(&self.pool, current_num_threads);
        Ok(vec![format!("threads: {threads}")])
    }

    fn set_storage(&mut self, args: &str) -> Reply {
        self.settings.storage = match args.to_ascii_lowercase().as_str() {
            "i16" | "compressed" => Storage::Compressed,
            "f32" => Storage::F32,
            _ => return Err(Wrong::Usage),
        };
        Ok(vec![])
    }

    // -- the tree ----------------------------------------------------------

    fn build_tree(&mut self, _: &str) -> Reply {
        let (storage, algo) = (self.settings.storage, self.settings.algo);
        // checked before the old tree goes: a tree that is refused costs nothing
        let old = self.game.as_ref().map_or(0, |g| g.engine.arena_bytes());
        let cap = memory_cap(old);
        if self.settings.players == 3 {
            let config = self.settings.mw_spot()?;
            let spot = on(&self.pool, || {
                let most = node_budget(cap, &config.ranges.each_ref(), storage);
                let spot = MwSpot::new_with_limit(config, Some(most))?;
                check_room(need_mw(&spot, storage, algo), cap)?;
                Ok::<_, String>(spot)
            })?;
            self.free_tree("")?;
            let mut solver = MwSolver::new(Arc::new(spot), storage);
            solver.algo = algo;
            solver.use_isomorphism = self.settings.use_isomorphism;
            return Ok(self
                .game
                .insert(Game {
                    engine: Engine::Mw(solver),
                    gap: None,
                })
                .size());
        }
        let config = self.settings.spot()?;
        let spot = on(&self.pool, || {
            let most = node_budget(cap, &[&config.range_oop, &config.range_ip], storage);
            let spot = Spot::new_with_limit(config, Some(most))?;
            check_room(need_hu(&spot, storage, algo), cap)?;
            Ok::<_, String>(spot)
        })?;
        note_idle_removals(&spot.tree.idle_removals);
        self.free_tree("")?;
        let mut solver = Solver::with_storage(Arc::new(spot), storage);
        solver.algo = algo;
        solver.use_isomorphism = self.settings.use_isomorphism;
        Ok(self
            .game
            .insert(Game {
                engine: Engine::Hu(solver),
                gap: None,
            })
            .size())
    }

    fn free_tree(&mut self, _: &str) -> Reply {
        self.game = None;
        self.lost = None;
        Ok(vec![])
    }

    fn dump_tree(&mut self, args: &str) -> Reply {
        let (path, kind) = file_path(args)?;
        let full = match kind.to_ascii_lowercase().as_str() {
            "" | "small" => false,
            "full" => true,
            _ => {
                return Err(
                    format!("after the path comes small or full, not {kind:?}; {SPACES}").into(),
                )
            }
        };
        self.with_game(|game| {
            let percent = game.gap.map(|gap| gap / game.pot() * 100.0);
            match &mut game.engine {
                Engine::Hu(solver) => match full {
                    true => solver.save(path),
                    false => solver.save_small(path, percent),
                },
                Engine::Mw(solver) => {
                    if full {
                        solver.ensure_symmetric();
                    }
                    replace_file(path, |w| match full {
                        true => multiway::save::save(solver, percent, w),
                        false => multiway::save::save_small(solver, percent, w),
                    })
                }
            }
            .map_err(|e| format!("cannot save {path}: {e}"))
        })?;
        Ok(vec![])
    }

    fn load_tree(&mut self, args: &str) -> Reply {
        let (path, more) = file_path(args)?;
        if !more.is_empty() {
            return Err(SPACES.into());
        }
        let storage = self.settings.storage;
        // the tree in hand stays until the new one is there
        let loaded = on(&self.pool, || load_any_tree(path, storage))
            .map_err(|e| format!("cannot load {path}: {e}"))?;
        match &loaded {
            Engine::Hu(solver) => self.settings.adopt_hu(solver),
            Engine::Mw(solver) => self.settings.adopt_mw(solver),
        }
        self.lost = None;
        let game = self.game.insert(Game {
            engine: loaded,
            gap: None,
        });
        let mut out = game.size();
        out.push(format!("iteration: {}", game.engine.iteration()));
        Ok(out)
    }

    /// Work on the tree, on the threads the script asked for.
    fn with_game<R: Send>(
        &mut self,
        work: impl FnOnce(&mut Game) -> Result<R, String> + Send,
    ) -> Result<R, String> {
        let Some(game) = &mut self.game else {
            return Err(self.lost.as_deref().unwrap_or(NO_TREE).to_string());
        };
        on(&self.pool, || work(game))
    }

    // -- the solve ---------------------------------------------------------

    fn go(&mut self, args: &str) -> Reply {
        let goal = self.goal(args)?;
        self.start(goal)
    }

    fn solve_sync(&mut self, args: &str) -> Reply {
        let goal = self.goal(args)?;
        if goal.is_endless() {
            return Err(ENDLESS.into());
        }
        self.start(goal)?;
        self.wait_for_solver("")
    }

    fn stop(&mut self, _: &str) -> Reply {
        self.halt();
        Ok(self.with_game(|game| Ok(game.progress()))?)
    }

    fn wait_for_solver(&mut self, _: &str) -> Reply {
        if self.run.as_ref().is_some_and(|r| r.endless) {
            return Err(format!("{ENDLESS}; call stop").into());
        }
        self.join();
        Ok(self.with_game(|game| Ok(game.progress()))?)
    }

    /// `[<n> [unit]]` and the accuracy asked for.
    fn goal(&mut self, args: &str) -> Result<Goal, Wrong> {
        let pot = self.with_game(|game| Ok(game.pot()))?;
        let mut goal = Goal {
            percent: match self.settings.accuracy {
                Accuracy::Percent(x) => x,
                Accuracy::Chips(x) => x / pot * 100.0,
            },
            rounds: None,
            time: None,
        };
        let (n, unit) = cut(args);
        if n.is_empty() {
            return Ok(goal);
        }
        let seconds = match unit.to_ascii_lowercase().as_str() {
            "" | "iterations" | "steps" => {
                let rounds = n.parse::<u32>().ok().filter(|n| *n > 0);
                let whole = || format!("{n:?} is not a whole number from 1 to {}", u32::MAX);
                goal.rounds = Some(rounds.ok_or_else(whole)?);
                return Ok(goal);
            }
            "seconds" => 1.0,
            "minutes" => 60.0,
            _ => return Err(Wrong::Usage),
        };
        let time = Duration::try_from_secs_f64(above_zero(number(n)?, "the time")? * seconds);
        goal.time = Some(time.map_err(|e| e.to_string())?);
        Ok(goal)
    }

    fn start(&mut self, goal: Goal) -> Reply {
        let algo = self.settings.algo;
        self.with_game(|game| {
            // these come with the first round, so no build has counted them
            // if the algorithm was changed since
            let (more, tree) = match &game.engine {
                Engine::Hu(s) if s.has_preds() => (0, 0),
                Engine::Mw(s) if s.preds.is_some() => (0, 0),
                Engine::Hu(s) => (s.spot.pred_bytes_for(s.storage, algo), s.spot.tree_bytes()),
                Engine::Mw(s) => (mw_pred_bytes(&s.spot, s.storage, algo), s.spot.tree.bytes()),
            };
            let exceed = more > 0
                && match manual_memory_cap() {
                    Some(cap) => (game.engine.arena_bytes() + tree + more) as f64 > cap,
                    None => more as f64 > memory_cap(0),
                };
            if exceed {
                return Err(format!(
                    "{} needs {:.1} MB more than there is",
                    algo.name(),
                    more as f64 / 1e6
                ));
            }
            either!(&mut game.engine, s => s.algo = algo);
            Ok(())
        })?;
        let mut game = self.game.take().ok_or(NO_TREE)?;
        let stop = Arc::new(AtomicBool::new(false));
        let endless = goal.is_endless();
        let (pool, stopped) = (self.pool.clone(), stop.clone());
        let worker = std::thread::spawn(move || {
            on(&pool, || game.solve(&goal, &stopped));
            game
        });
        self.run = Some(Run {
            worker,
            stop,
            endless,
        });
        Ok(vec![])
    }

    /// Wait for the solve to end, if there is one, and take the tree back.
    fn join(&mut self) {
        if let Some(run) = self.run.take() {
            match run.worker.join() {
                Ok(game) => self.game = Some(game),
                Err(panic) => {
                    let why = panic_text(&*panic);
                    self.lost = Some(format!("the solve crashed and its tree is gone: {why}"));
                }
            }
        }
    }

    /// End the solve after the round it is in.
    fn halt(&mut self) {
        if let Some(run) = &self.run {
            run.stop.store(true, Ordering::Relaxed);
        }
        self.join();
    }

    // -- a node ------------------------------------------------------------

    /// Work at the node `id` names. The runouts the solver left out because
    /// their suits mirror another one are filled in.
    fn at<R: Send>(
        &mut self,
        id: &str,
        work: impl FnOnce(&mut Game, &Place) -> Result<R, String> + Send,
    ) -> Result<R, Wrong> {
        if id.is_empty() || id.contains(char::is_whitespace) {
            return Err(Wrong::Usage);
        }
        Ok(self.with_game(|game| {
            game.engine.ensure_symmetric();
            let place = Place::find(&game.engine, id)?;
            work(game, &place)
        })?)
    }

    fn show_node(&mut self, args: &str) -> Reply {
        self.at(args, |game, place| Ok(place.describe(&game.engine)))
    }

    fn show_children(&mut self, args: &str) -> Reply {
        self.at(args, |game, place| {
            let mut out = Vec::new();
            for (i, way) in place.ways(&game.engine).into_iter().enumerate() {
                out.push(format!("child {i}: {}", way.label));
                out.extend(place.after(way).describe(&game.engine));
            }
            Ok(out)
        })
    }

    fn show_strategy(&mut self, args: &str) -> Reply {
        self.at(args, |game, place| match &game.engine {
            Engine::Hu(solver) => {
                let spot = &solver.spot;
                let node = &spot.tree.nodes[place.node as usize];
                if node.kind != KIND_ACTION {
                    return Err(format!("nobody acts at {}", place.id));
                }
                let hands = &spot.hands[node.player as usize];
                let play = solver.average_strategy(place.node, node);
                Ok((play.chunks(hands.len()))
                    .map(|action| place.row(hands, 0.0, |i| action[i]))
                    .collect())
            }
            Engine::Mw(solver) => {
                let spot = &solver.spot;
                let node = &spot.tree.nodes[place.node as usize];
                if node.kind != KIND_ACTION {
                    return Err(format!("nobody acts at {}", place.id));
                }
                let hands = &spot.hands[node.player as usize];
                let play = solver.average_strategy(place.node);
                Ok((play.chunks(hands.len()))
                    .map(|action| place.row(hands, 0.0, |i| action[i]))
                    .collect())
            }
        })
    }

    fn show_range(&mut self, args: &str) -> Reply {
        let (who, id) = cut(args);
        let usage = self.game.as_ref().map_or(2, |g| g.engine.num_players());
        if id.is_empty() || id.contains(char::is_whitespace) || !is_seat_token(who) {
            return Err(if usage == 3 {
                "usage: show_range <OOP|MID|IP> <node>".into()
            } else {
                Wrong::Usage
            });
        }
        let Some(game) = &self.game else {
            return Err(self.lost.as_deref().unwrap_or(NO_TREE).into());
        };
        let p = engine_seat(
            who,
            game.engine.num_players(),
            "show_range <OOP|MID|IP> <node>",
        )?;
        self.at(id, |game, place| match &game.engine {
            Engine::Hu(solver) => {
                let reach = &solver.walk_path(&place.path)?.reach[p];
                Ok(vec![place.row(&solver.spot.hands[p], 0.0, |i| reach[i])])
            }
            Engine::Mw(solver) => {
                let (_, reach, _) = multiway::query::walk(solver, &place.path)?;
                Ok(vec![place.row(&solver.spot.hands[p], 0.0, |i| reach[p][i])])
            }
        })
    }

    /// Three rows: EV, how much of the other range(s) each hand meets, equity.
    fn calc_ev(&mut self, args: &str) -> Reply {
        let (who, id) = cut(args);
        let usage = self.game.as_ref().map_or(2, |g| g.engine.num_players());
        if id.is_empty() || id.contains(char::is_whitespace) || !is_seat_token(who) {
            return Err(if usage == 3 {
                "usage: calc_ev <OOP|MID|IP> <node>".into()
            } else {
                Wrong::Usage
            });
        }
        let Some(game) = &self.game else {
            return Err(self.lost.as_deref().unwrap_or(NO_TREE).into());
        };
        let p = engine_seat(
            who,
            game.engine.num_players(),
            "calc_ev <OOP|MID|IP> <node>",
        )?;
        self.at(id, |game, place| match &game.engine {
            Engine::Hu(solver) => {
                let view = &solver.node_view(&place.path)?.players[p].hands;
                let row = |none: f32, value: fn(&HandView) -> f32| {
                    place.row(&solver.spot.hands[p], none, |i| value(&view[i]))
                };
                Ok(vec![
                    row(f32::NAN, |h| h.ev.unwrap_or(f32::NAN)),
                    row(0.0, |h| h.valid),
                    row(f32::NAN, |h| h.eq.unwrap_or(f32::NAN)),
                ])
            }
            Engine::Mw(solver) => {
                let asked = multiway::query::Values::Only(p);
                let view = &multiway::query::view(solver, &place.path, asked)?.players[p].hands;
                let row = |none: f32, value: fn(&HandView) -> f32| {
                    place.row(&solver.spot.hands[p], none, |i| value(&view[i]))
                };
                Ok(vec![
                    row(f32::NAN, |h| h.ev.unwrap_or(f32::NAN)),
                    row(0.0, |h| h.valid),
                    row(f32::NAN, |h| h.eq.unwrap_or(f32::NAN)),
                ])
            }
        })
    }

    fn calc_results(&mut self, _: &str) -> Reply {
        self.at("r:0", |game, place| {
            let mut out = Vec::new();
            let push_evs =
                |out: &mut Vec<String>, names: &[&str], players: &[crate::query::PlayerView]| {
                    for (who, side) in names.iter().zip(players) {
                        // by reach x valid, or the EVs do not add up to the pot
                        let (mut sum, mut mass) = (0f64, 0f64);
                        for hand in &side.hands {
                            if let Some(ev) = hand.ev {
                                let weight = hand.reach as f64 * hand.valid as f64;
                                sum += ev as f64 * weight;
                                mass += weight;
                            }
                        }
                        out.push(format!("{who} EV: {}", sum / mass));
                    }
                };
            match &game.engine {
                Engine::Hu(solver) => {
                    let view = solver.node_view(&place.path)?;
                    push_evs(&mut out, &PLAYERS_2, &view.players);
                }
                Engine::Mw(solver) => {
                    let all = multiway::query::Values::All;
                    let view = multiway::query::view(solver, &place.path, all)?;
                    push_evs(&mut out, &PLAYERS_3, &view.players);
                }
            }
            out.extend(game.progress());
            Ok(out)
        })
    }

    // -- locks -------------------------------------------------------------

    fn lock_node(&mut self, args: &str) -> Reply {
        let (id, freqs) = cut(args);
        let freqs = numbers::<f32>(freqs)?;
        self.lock(id, |game, place| {
            Ok(if !freqs.is_empty() {
                Some(LockMode::Range { freqs })
            } else if place.is_locked(&game.engine) {
                None // as it is: `set_strategy` before `lock_node` is an old habit
            } else {
                Some(LockMode::Freeze)
            })
        })
    }

    fn set_strategy(&mut self, args: &str) -> Reply {
        let (id, play) = cut(args);
        if play.is_empty() {
            return Err(Wrong::Usage);
        }
        self.lock(id, |game, place| {
            let edits = place.read_play(&game.engine, play)?;
            Ok(Some(LockMode::Hands { edits }))
        })
    }

    /// Lock a node (None: leave it as it is) and say how often the whole range
    /// takes each action now.
    fn lock(
        &mut self,
        id: &str,
        mode: impl FnOnce(&Game, &Place) -> Result<Option<LockMode>, String> + Send,
    ) -> Reply {
        self.at(id, |game, place| {
            let chosen = mode(game, place)?;
            let mut shares = match &mut game.engine {
                Engine::Hu(solver) => {
                    if let Some(mode) = chosen {
                        let label = solver.path_description(&place.path)?;
                        solver.lock_node(&place.path, mode, label)?;
                        solver.ensure_symmetric();
                        game.gap = None;
                    }
                    let (_, mut shares) = solver.action_shares(&place.path, &[])?;
                    if shares.is_empty() {
                        let node = &solver.spot.tree.nodes[place.node as usize];
                        if node.kind == KIND_ACTION {
                            let (p, na) = (node.player as usize, node.num_children as usize);
                            let hands = &solver.spot.hands[p];
                            let sigma = solver.average_strategy(place.node, node);
                            shares =
                                fallback_shares(place, hands, &solver.spot.weights[p], &sigma, na);
                        }
                    }
                    shares
                }
                Engine::Mw(solver) => {
                    if let Some(mode) = chosen {
                        let label = solver.path_description(&place.path)?;
                        solver.lock_node(&place.path, mode, label)?;
                        solver.ensure_symmetric();
                        game.gap = None;
                    }
                    let (idx, reach, _) = multiway::query::walk(solver, &place.path)?;
                    let node = &solver.spot.tree.nodes[idx as usize];
                    if node.kind == KIND_ACTION {
                        let (p, na) = (node.player as usize, node.num_children as usize);
                        let hands = &solver.spot.hands[p];
                        let sigma = solver.average_strategy(idx);
                        let mut shares = fallback_shares(place, hands, &reach[p], &sigma, na);
                        if shares.is_empty() {
                            shares =
                                fallback_shares(place, hands, &solver.spot.weights[p], &sigma, na);
                        }
                        shares
                    } else {
                        Vec::new()
                    }
                }
            };
            let shares: Vec<String> = shares.drain(..).map(|x| round(x).to_string()).collect();
            Ok(vec![format!("frequencies: {}", shares.join(" "))])
        })
    }

    fn unlock_node(&mut self, args: &str) -> Reply {
        self.at(args, |game, place| {
            let removed = either!(&mut game.engine, s => s.unlock_node(&place.path)?);
            game.gap = game.gap.filter(|_| !removed);
            Ok(vec![format!("removed: {}", removed as usize)])
        })
    }

    fn clear_locks(&mut self, _: &str) -> Reply {
        Ok(self.with_game(|game| {
            let removed = either!(&mut game.engine, s => s.clear_all_locks());
            game.gap = game.gap.filter(|_| removed == 0);
            Ok(vec![format!("removed: {removed}")])
        })?)
    }
}

fn fallback_shares(
    place: &Place,
    hands: &[HandInfo],
    weights: &[f32],
    sigma: &[f32],
    na: usize,
) -> Vec<f64> {
    let nh = hands.len();
    let (mut sums, mut total) = (vec![0f64; na], 0f64);
    for (i, h) in hands.iter().enumerate() {
        if !place.can_hold(h) {
            continue;
        }
        let w = weights[i] as f64;
        if w <= 0.0 {
            continue;
        }
        total += w;
        for (a, sum) in sums.iter_mut().enumerate() {
            *sum += w * sigma[a * nh + i] as f64;
        }
    }
    if total <= 1e-12 {
        return Vec::new();
    }
    for sum in &mut sums {
        *sum /= total;
    }
    sums
}

impl Drop for UpiSession {
    fn drop(&mut self) {
        self.halt();
    }
}

/// A node, found by its id: `r:0`, then a step for each action and card on the
/// way there. Tracks exact `f64` chip contributions since the root so three-player
/// displays and `b<amount>` ids avoid `f32` rounding drift from `MwNode.put`.
struct Place {
    id: String,
    path: Vec<PathStep>,
    node: u32,
    dealt: Dealt,
    put: [f64; multiway::NP],
    street_bet: [f64; multiway::NP],
}

/// One way on from a node.
struct Way {
    step: PathStep,
    /// The step as an id has it: `f`, `c`, `b50`, `9d`.
    word: String,
    /// The same for people: `Bet 50 (50%)`.
    label: String,
    node: u32,
    /// Acting player and exact `f64` action for three-player chip tracking.
    mw_step: Option<(usize, Action)>,
}

impl Place {
    fn find(engine: &Engine, id: &str) -> Result<Place, String> {
        let mut words = id.split(':').peekable();
        if words.next_if(|w| w.eq_ignore_ascii_case("r")).is_none() {
            return Err(format!("a node id starts with r:0, not with {id:?}"));
        }
        words.next_if_eq(&"0");
        let mut place = Place {
            id: "r:0".to_string(),
            path: Vec::new(),
            node: 0,
            dealt: Dealt::default(),
            put: [0.0; multiway::NP],
            street_bet: [0.0; multiway::NP],
        };
        for word in words {
            let mut ways = place.ways(engine);
            let Some(i) = pick(&ways, word) else {
                let choices: Vec<String> = match ways.first().map(|w| &w.step) {
                    None => return Err(format!("the hand is over at {}", place.id)),
                    Some(PathStep::Card { card }) => vec![format!("a card, like {card}")],
                    Some(_) => (ways.iter())
                        .map(|w| format!("{} ({})", w.word, w.label))
                        .collect(),
                };
                let choices = choices.join(", ");
                return Err(format!("no {word:?} at {}, only {choices}", place.id));
            };
            place = place.after(ways.swap_remove(i));
        }
        Ok(place)
    }

    fn ways(&self, engine: &Engine) -> Vec<Way> {
        match engine {
            Engine::Hu(solver) => {
                let tree = &solver.spot.tree;
                let node = &tree.nodes[self.node as usize];
                let child = |i: usize| tree.children[node.children_start as usize + i];
                match node.kind {
                    KIND_ACTION => (solver.action_views(self.node).into_iter().enumerate())
                        .map(|(index, action)| {
                            let next = child(index);
                            let put = tree.nodes[next as usize].put[node.player as usize];
                            Way {
                                step: PathStep::Action { index },
                                word: match action.kind.as_str() {
                                    "fold" => "f".to_string(),
                                    "check" | "call" => "c".to_string(),
                                    // all the player has put in since the root
                                    _ => {
                                        format!(
                                            "b{}",
                                            engine.put_text(put - tree.config.starting_pot / 2.0)
                                        )
                                    }
                                },
                                label: action.label,
                                node: next,
                                mw_step: None,
                            }
                        })
                        .collect(),
                    KIND_CHANCE => self.cards(child),
                    _ => Vec::new(),
                }
            }
            Engine::Mw(solver) => {
                let tree = &solver.spot.tree;
                let node = &tree.nodes[self.node as usize];
                let child = |i: usize| tree.children[node.children_start as usize + i];
                match node.kind {
                    KIND_ACTION => {
                        let me = node.player as usize;
                        let actions = tree.node_actions(node);
                        multiway::query::action_views(solver, self.node)
                            .into_iter()
                            .enumerate()
                            .map(|(index, view)| {
                                let next = child(index);
                                let raw = actions[index];
                                let word = match raw {
                                    Action::Fold => "f".to_string(),
                                    Action::Check | Action::Call(_) => "c".to_string(),
                                    Action::Bet(to) | Action::Raise(to) => {
                                        let total = self.put[me] + (to - self.street_bet[me]);
                                        format!("b{}", round(total))
                                    }
                                };
                                Way {
                                    step: PathStep::Action { index },
                                    word,
                                    label: view.label,
                                    node: next,
                                    mw_step: Some((me, raw)),
                                }
                            })
                            .collect()
                    }
                    KIND_CHANCE => self.cards(child),
                    _ => Vec::new(),
                }
            }
        }
    }

    /// The cards that can come here, each with its `child` in the tree.
    fn cards(&self, child: impl Fn(usize) -> u32) -> Vec<Way> {
        (0..NUM_CARDS as Card)
            .filter(|&c| child(c as usize) != SENTINEL && !self.dealt.contains(c))
            .map(|c| {
                let card = card_to_string(c);
                Way {
                    step: PathStep::Card { card: card.clone() },
                    word: card.clone(),
                    label: card,
                    node: child(c as usize),
                    mw_step: None,
                }
            })
            .collect()
    }

    fn after(&self, way: Way) -> Place {
        let mut path = self.path.clone();
        let mut put = self.put;
        let mut street_bet = self.street_bet;
        let dealt = match &way.step {
            PathStep::Card { card } => {
                street_bet = [0.0; multiway::NP];
                card_from_str(card).map_or(self.dealt, |c| self.dealt.push(c))
            }
            PathStep::Action { .. } => {
                if let Some((me, action)) = way.mw_step {
                    match action {
                        Action::Call(to) | Action::Bet(to) | Action::Raise(to) => {
                            put[me] += to - street_bet[me];
                            street_bet[me] = to;
                        }
                        Action::Fold | Action::Check => {}
                    }
                }
                self.dealt
            }
        };
        path.push(way.step);
        Place {
            id: format!("{}:{}", self.id, way.word),
            path,
            node: way.node,
            dealt,
            put,
            street_bet,
        }
    }

    fn is_locked(&self, engine: &Engine) -> bool {
        // a lock lies on the one runout of its kind that is solved
        match engine {
            Engine::Hu(solver) => {
                let solved = solver.walk_path(&solver.canonical_path(&self.path));
                solved.is_ok_and(|w| solver.locks.contains_key(&w.node_idx))
            }
            Engine::Mw(solver) => {
                let solved = multiway::query::walk(solver, &solver.canonical_path(&self.path));
                solved.is_ok_and(|(idx, _, _)| solver.locks.contains_key(&idx))
            }
        }
    }

    /// Six lines: id, kind, board, chips put in since the root with the pot
    /// they started from, number of children, flags.
    fn describe(&self, engine: &Engine) -> Vec<String> {
        let (kind, player) = either!(engine, s => {
            let node = &s.spot.tree.nodes[self.node as usize];
            (node.kind, node.player as usize)
        });
        let (players, put): (&[&str], Vec<f64>) = match engine {
            Engine::Hu(solver) => {
                let node = &solver.spot.tree.nodes[self.node as usize];
                let half = engine.pot() / 2.0;
                (&PLAYERS_2, node.put.map(|put| put - half).to_vec())
            }
            Engine::Mw(_) => (&PLAYERS_3, self.put.to_vec()),
        };
        let kind = match kind {
            KIND_ACTION => format!("{}_DEC", players[player]),
            KIND_CHANCE => "SPLIT_NODE".to_string(),
            _ => "END_NODE".to_string(),
        };
        let dealt = &self.dealt.cards[..self.dealt.len as usize];
        let board: Vec<String> = (engine.board().iter().chain(dealt))
            .map(|&c| card_to_string(c))
            .collect();
        let mut chips: Vec<String> = put.iter().map(|&x| engine.put_text(x)).collect();
        chips.push(engine.pot().to_string());
        let locked = ["", " locked"][self.is_locked(engine) as usize];
        vec![
            self.id.clone(),
            kind,
            board.join(" "),
            chips.join(" "),
            format!("{} children", self.ways(engine).len()),
            format!("flags:{locked}"),
        ]
    }

    /// One number for each of the 1326 combos in the order of `hand_order`;
    /// `none` for those that are not in the range or hold a dealt card.
    fn row(&self, hands: &[HandInfo], none: f32, value: impl Fn(usize) -> f32) -> String {
        let mut all = vec![none; NUM_COMBOS];
        for (i, hand) in hands.iter().enumerate() {
            if self.can_hold(hand) {
                all[combo_index(hand.c1, hand.c2)] = value(i);
            }
        }
        let words: Vec<String> = (all.iter())
            .map(|x| match x.is_nan() {
                true => "nan".to_string(),
                false => (x + 0.0).to_string(), // no -0
            })
            .collect();
        words.join(" ")
    }

    fn can_hold(&self, hand: &HandInfo) -> bool {
        !self.dealt.contains(hand.c1) && !self.dealt.contains(hand.c2)
    }

    /// What `set_strategy` was given for each hand: one frequency per action
    /// for all of them, a row of 1326 per action, or hands with their own.
    fn read_play(&self, engine: &Engine, text: &str) -> Result<Vec<HandEdit>, String> {
        let (hands, player_name, na, mirror_swaps) = match engine {
            Engine::Hu(solver) => {
                let spot = &solver.spot;
                let node = &spot.tree.nodes[self.node as usize];
                if node.kind != KIND_ACTION {
                    return Err(format!("nobody acts at {}", self.id));
                }
                let (p, na) = (node.player as usize, node.num_children as usize);
                let swaps = (solver.use_isomorphism && spot.suit_perms.len() > 1)
                    .then(|| (spot.perms_fixing(&self.dealt), &spot.hand_perm[p][..]));
                (&spot.hands[p], PLAYERS_2[p], na, swaps)
            }
            Engine::Mw(solver) => {
                let spot = &solver.spot;
                let node = &spot.tree.nodes[self.node as usize];
                if node.kind != KIND_ACTION {
                    return Err(format!("nobody acts at {}", self.id));
                }
                let (p, na) = (node.player as usize, node.num_children as usize);
                let dealt = &self.dealt.cards[..self.dealt.len as usize];
                let swaps = (solver.use_isomorphism && spot.suit_perms.len() > 1)
                    .then(|| (spot.perms_fixing(dealt), &spot.hand_perm[p][..]));
                (&spot.hands[p], PLAYERS_3[p], na, swaps)
            }
        };
        let words: Vec<&str> = text.split_whitespace().collect();
        let mut play: Vec<Option<Vec<f32>>> = vec![None; hands.len()];
        let mut is_rows = false;
        if words.len() == na {
            play.fill(Some(numbers(text)?));
        } else if words.len() == na * NUM_COMBOS && words.iter().all(|w| w.parse::<f32>().is_ok()) {
            let rows: Vec<f32> = numbers(text)?;
            for (hand, play) in hands.iter().zip(&mut play) {
                let combo = combo_index(hand.c1, hand.c2);
                *play = Some(rows.chunks(NUM_COMBOS).map(|row| row[combo]).collect());
            }
            is_rows = true;
        } else if words.len().is_multiple_of(na + 1)
            // `99` is a hand too
            && (number(words[0]).is_err() || Range::parse(words[0]).is_ok())
        {
            for group in words.chunks(na + 1) {
                let named = Range::parse(group[0])?;
                let freqs: Vec<f32> = numbers(&group[1..].join(" "))?;
                let mut found = false;
                for (hand, play) in hands.iter().zip(&mut play) {
                    if named.weights[combo_index(hand.c1, hand.c2)] > 0.0 && self.can_hold(hand) {
                        *play = Some(freqs.clone());
                        found = true;
                    }
                }
                if !found {
                    return Err(format!("no {} in {}'s range here", group[0], player_name));
                }
            }
        } else {
            return Err(format!(
                "expected {na} frequencies, {na} rows of {NUM_COMBOS}, \
                 or hands with {na} frequencies each; got {} words",
                words.len()
            ));
        }
        // Validate and normalize every live hand BEFORE mirror averaging so
        // invalid, negative, all-zero, or opposite unnormalized rows are never
        // masked by averaging across suit mirrors.
        for (hand, slot) in hands.iter().zip(&mut play) {
            if !self.can_hold(hand) {
                *slot = None;
                continue;
            }
            let Some(freqs) = slot.as_mut() else {
                continue;
            };
            let combo = combo_to_string(hand.c1, hand.c2);
            if freqs.iter().any(|x| !x.is_finite() || *x < 0.0) {
                return Err(format!("{combo} has invalid or negative frequency"));
            }
            let sum: f64 = freqs.iter().map(|&x| x as f64).sum();
            if sum <= 1e-9 {
                return Err(format!("{combo} takes no action at all"));
            }
            for x in freqs.iter_mut() {
                *x = (*x as f64 / sum) as f32;
            }
        }
        if is_rows {
            if let Some((swaps, hand_perm)) = mirror_swaps {
                even_out_mirrors(&swaps, hand_perm, &mut play);
            }
        }
        let mut edits = Vec::new();
        for (hand, play) in hands.iter().zip(play) {
            let Some(freqs) = play else {
                continue;
            };
            edits.push(HandEdit {
                combo: combo_to_string(hand.c1, hand.c2),
                freqs,
            });
        }
        Ok(edits)
    }
}

/// Hands the board's suits make alike must be locked alike, but a solve
/// leaves them a little apart. Give such hands their common average, so
/// that rows from `show_strategy` can go back in. Hands further apart were
/// meant to differ, which `lock_node` refuses.
fn even_out_mirrors(swaps: &[usize], hand_perm: &[Vec<u16>], play: &mut [Option<Vec<f32>>]) {
    let given = play.to_vec();
    for (i, play) in play.iter_mut().enumerate() {
        let Some(own) = play else { continue };
        let alike: Vec<&Vec<f32>> = (swaps.iter())
            .filter_map(|&k| given[hand_perm[k][i] as usize].as_ref())
            .collect();
        for (a, x) in own.iter_mut().enumerate() {
            let near = |other: &&Vec<f32>| (other[a] - *x).abs() <= MIRROR_SLACK;
            if alike.iter().all(near) {
                let sum: f64 = alike.iter().map(|other| other[a] as f64).sum();
                *x = (sum / alike.len() as f64) as f32;
            }
        }
    }
}

/// The way a word of a node id names: by `Way::word`, an action also by its
/// number (`a0`), a card also with a `c` before it (`c9d`), and a bet that is
/// not exactly there as the nearest one within `BET_SLACK`.
fn pick(ways: &[Way], word: &str) -> Option<usize> {
    let is = |word: &str| ways.iter().position(|w| w.word.eq_ignore_ascii_case(word));
    let word = word.to_ascii_lowercase();
    if let Some(i) = is(&word) {
        return Some(i);
    }
    if let PathStep::Card { .. } = ways.first()?.step {
        return is(word.strip_prefix('c')?);
    }
    if let Some(index) = word.strip_prefix('a') {
        return index.parse().ok().filter(|i| *i < ways.len());
    }
    let bet = |word: &str| number(word.strip_prefix('b')?).ok();
    let wanted = bet(&word)?;
    (ways.iter().enumerate())
        .filter_map(|(i, w)| Some((i, (bet(&w.word)? - wanted).abs())))
        .filter(|(_, off)| *off <= BET_SLACK)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// A removal with a wrong amount would go unnoticed otherwise. One line for
/// all: a script that does not read stderr must not get stuck on it.
fn note_idle_removals(idle: &[Vec<f64>]) {
    let Some(first) = idle.first() else { return };
    let chips: Vec<_> = first.iter().map(f64::to_string).collect();
    let more = match idle.len() - 1 {
        0 => String::new(),
        n => format!(" (and {n} more)"),
    };
    eprintln!(
        "  no such bet to take away: remove_line {}{more}",
        chips.join(" ")
    );
}

/// Do heavy work on the threads the script asked for.
fn on<R: Send>(pool: &Option<Arc<ThreadPool>>, work: impl FnOnce() -> R + Send) -> R {
    match pool {
        Some(pool) => pool.install(work),
        None => work(),
    }
}

fn manual_memory_cap() -> Option<f64> {
    std::env::var("SOLVER_MEM_MB")
        .ok()
        .and_then(|mb| mb.parse::<f64>().ok())
        .filter(|mb| mb.is_finite() && *mb > 0.0)
        .map(|mb| mb * 1e6)
}

/// Bytes a new tree may take, by the server's rule: SOLVER_MEM_MB, or four
/// fifths of the memory that is free or comes `back` with the old tree.
fn memory_cap(back: u64) -> f64 {
    manual_memory_cap().unwrap_or_else(|| {
        let free = sysmem::avail_mem_mb().map_or(48_000.0, |mb| (mb * 0.8).min(48_000.0));
        (free + 0.8 * back as f64 / 1e6) * 1e6
    })
}

/// Nodes after which a tree is given up while it is being built, because
/// `check_room` would refuse it: about 100 bytes each, and arenas for the
/// smaller range at a quarter of what they usually take.
fn node_budget(cap: f64, ranges: &[&String], storage: Storage) -> usize {
    let hands = (ranges.iter())
        .filter_map(|text| Range::parse(text).ok())
        .map(|range| range.weights.iter().filter(|w| **w > 0.0).count())
        .min();
    let entry = match storage {
        Storage::F32 => 8.0,
        Storage::Compressed => 4.0,
    };
    // at least two actions on at least a quarter of the nodes
    let arena = 0.5 * entry * hands.unwrap_or(1) as f64 / 4.0;
    ((cap / arena.max(100.0)) as usize).max(1000)
}

fn check_room(need: u64, cap: f64) -> Result<(), String> {
    if need as f64 > cap {
        return Err(format!(
            "the tree is too large: it needs {:.1} MB, there is room for {:.1} MB \
             (set SOLVER_MEM_MB to override)",
            need as f64 / 1e6,
            cap / 1e6
        ));
    }
    Ok(())
}

/// Bytes a tree of two players takes, and one of three.
fn need_hu(spot: &Spot, storage: Storage, algo: Algorithm) -> u64 {
    spot.arena_bytes_for_algo(storage, algo) + spot.tree_bytes()
}

fn need_mw(spot: &MwSpot, storage: Storage, algo: Algorithm) -> u64 {
    spot.arena_bytes(storage) + mw_pred_bytes(spot, storage, algo) + spot.tree.bytes()
}

fn mw_pred_bytes(spot: &MwSpot, storage: Storage, algo: Algorithm) -> u64 {
    if algo != Algorithm::PcfrPlus {
        return 0;
    }
    let e: u64 = spot.tree.data_size.iter().sum();
    match storage {
        Storage::F32 => e * 4,
        Storage::Compressed => e * 2 + spot.tree.nodes.len() as u64 * 4 * multiway::NP as u64,
    }
}

/// Open either a two-player or three-player save, refusing any file there is
/// no room for before its arenas are allocated.
fn load_any_tree(path: &str, storage: Storage) -> Result<Engine, String> {
    let mut file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut line = Vec::new();
    {
        let r = io::BufReader::new(&mut file);
        let n = r
            .take(64)
            .read_until(b'\n', &mut line)
            .map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("not a solver save file".to_string());
        }
    }
    if line.len() == 10 && known_magic(&line) {
        drop(file);
        check_room_for_save(path, storage)?;
        return Ok(Engine::Hu(Solver::load_with_storage(path, storage)?));
    }
    let first = String::from_utf8_lossy(&line);
    if multiway::save::known_magic(&first) {
        let cap = memory_cap(0);
        let most = {
            file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
            let hdr = multiway::save::peek(&mut file)?;
            node_budget(cap, &hdr.config.ranges.each_ref(), storage)
        };
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        let (hdr, spot) = multiway::save::check(&mut file, Some(most))?;
        let algo = match &hdr.algo {
            Some(a) => Algorithm::parse(a)?,
            None => Algorithm::Dcfr,
        };
        let locks = multiway::save::lock_bytes(&hdr, &spot);
        check_room(need_mw(&spot, storage, algo) + locks, cap)?;
        drop((hdr, spot));
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        let (solver, _) = multiway::save::load_with_limit(&mut file, storage, Some(most))?;
        return Ok(Engine::Mw(solver));
    }
    Err("not a solver save file".to_string())
}

/// Refuse a save of two players there is no room for before its arenas are
/// allocated. Whether the file is sound, the loader finds out.
fn check_room_for_save(path: &str, storage: Storage) -> Result<(), String> {
    /// The part of a save's header that says how large it gets.
    #[derive(Deserialize)]
    struct Header {
        config: SpotConfig,
        #[serde(default)]
        free_villain: Option<usize>,
    }
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut file = io::BufReader::new(file);
    let mut magic = [0u8; 10];
    if file.read_exact(&mut magic).is_err() || !known_magic(&magic) {
        return Err("not a solver save file".to_string());
    }
    let mut header = Vec::new();
    file.read_until(b'\n', &mut header)
        .map_err(|e| e.to_string())?;
    let header: Header = serde_json::from_slice(&header).map_err(|e| format!("bad header: {e}"))?;
    let mut config = header.config;
    // as the loader takes a save from before this switch
    (config.tree.carry_aggressor_through_checks).get_or_insert(true);
    (config.tree.single_action_rows).get_or_insert(true);
    let cap = memory_cap(0);
    let most = node_budget(cap, &[&config.range_oop, &config.range_ip], storage);
    let spot = Spot::new_lenient_with_limit(config, Some(most))?;
    let entry_bytes: u64 = match storage {
        Storage::F32 => 8,
        Storage::Compressed => 4,
    };
    let free_bytes = header
        .free_villain
        .filter(|&v| v < 2)
        .map_or(0, |v| spot.tree.data_size[v] * entry_bytes);
    // the loader reads a full save one player at a time, four bytes a number
    let copy = match is_small(&magic) {
        true => 0,
        false => spot.tree.data_size[0].max(spot.tree.data_size[1]) * 4,
    };
    let need = need_hu(&spot, storage, Algorithm::Dcfr) + copy + free_bytes;
    check_room(need, cap)
}

/// The app's version: the newest entry of the change log, which alone holds it.
/// Read when asked and never built in: a new entry must not rebuild the solver.
fn version() -> String {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../CHANGELOG.md");
    let log = std::fs::read_to_string(path).unwrap_or_default();
    let newest = log.lines().find_map(|line| {
        let (version, _date) = line.strip_prefix("## ")?.split_once(" - ")?;
        version
            .starts_with(|c: char| c.is_ascii_digit())
            .then_some(version)
    });
    format!(
        "GTOpen {}",
        newest.unwrap_or("(version unknown, no change log)")
    )
}

/// The 1326 combos in the order of every row of numbers.
fn hand_order() -> String {
    let combos: Vec<String> = (0..NUM_COMBOS)
        .map(combo_from_index)
        .map(|(c1, c2)| combo_to_string(c1, c2))
        .collect();
    combos.join(" ")
}

/// A range as the engine's text: from that text, or from 1326 weights in the
/// order of `hand_order`.
fn range_text(text: &str) -> Result<String, String> {
    let weights: Result<Vec<f32>, _> = text.split_whitespace().map(str::parse).collect();
    let (range, listed) = match weights {
        Ok(weights) if weights.len() == NUM_COMBOS => {
            if let Some(w) = weights.iter().find(|w| !(0.0..=1.0).contains(*w)) {
                return Err(format!("a weight is a number from 0 to 1, not {w}"));
            }
            (Range { weights }, true)
        }
        // `99 88` is a range, `0 0.5` a list that is too short
        weights => match (Range::parse(text), weights) {
            (Ok(range), _) => (range, false),
            (Err(_), Ok(w)) => {
                return Err(format!("expected {NUM_COMBOS} weights, got {}", w.len()))
            }
            (Err(e), Err(_)) => return Err(e),
        },
    };
    if range.is_empty() {
        return Err("the range has no hands".to_string());
    }
    if !listed {
        return Ok(text.to_string());
    }
    let short = range.to_string_compact();
    if Range::parse(&short).is_ok_and(|same| same.weights == range.weights) {
        return Ok(short);
    }
    // that rounds weights to three decimals: name every combo with its own
    let combos: Vec<String> = (range.weights.iter().enumerate())
        .filter(|(_, w)| **w > 0.0)
        .map(|(i, w)| {
            let (c1, c2) = combo_from_index(i);
            format!("{}:{w}", combo_to_string(c1, c2))
        })
        .collect();
    Ok(combos.join(","))
}

/// A donk bet leads into the last street's aggressor, so there is none on the
/// first street and none by the player who acts last.
fn can_donk(player: usize, street: usize) -> bool {
    player == 0 && street > 0
}

fn size_text(size: &BetSize) -> String {
    match size {
        BetSize::PotPct(percent) => percent.to_string(),
        BetSize::PrevMult(times) => format!("{times}x"),
        BetSize::AllIn => "a".to_string(),
        BetSize::AllInUpTo(percent) => format!("a{percent}"),
        BetSize::Geometric(streets, most) => {
            let streets = match streets {
                0 => String::new(),
                n => n.to_string(),
            };
            let most = most.map_or_else(String::new, |percent| percent.to_string());
            format!("{streets}e{most}")
        }
    }
}

fn storage_name(storage: Storage) -> &'static str {
    match storage {
        Storage::F32 => "f32",
        Storage::Compressed => "i16",
    }
}

/// The first word and what comes after it.
fn cut(text: &str) -> (&str, &str) {
    let (word, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    (word, rest.trim_start())
}

/// Map a player name to its role slot in `Settings` (`0 = OOP`, `1 = MID`, `2 = IP`).
fn role_slot(word: &str, players: usize, usage3: &str) -> Result<usize, Wrong> {
    if word.eq_ignore_ascii_case("OOP") {
        return Ok(0);
    }
    if word.eq_ignore_ascii_case("IP") {
        return Ok(2);
    }
    if word.eq_ignore_ascii_case("MID") {
        if players == 3 {
            return Ok(1);
        }
        return Err("MID is only for three-player spots; call set_players 3 first".into());
    }
    if players == 3 {
        Err(format!("usage: {usage3}").into())
    } else {
        Err(Wrong::Usage)
    }
}

fn is_seat_token(word: &str) -> bool {
    word.eq_ignore_ascii_case("OOP")
        || word.eq_ignore_ascii_case("MID")
        || word.eq_ignore_ascii_case("IP")
}

/// Map a player name to the active engine's seat index (`0..players`).
fn engine_seat(word: &str, players: usize, usage3: &str) -> Result<usize, Wrong> {
    if word.eq_ignore_ascii_case("OOP") {
        return Ok(0);
    }
    if word.eq_ignore_ascii_case("IP") {
        return Ok(players - 1);
    }
    if word.eq_ignore_ascii_case("MID") {
        if players == 3 {
            return Ok(1);
        }
        return Err("the current tree has two players, not MID".into());
    }
    if players == 3 {
        Err(format!("usage: {usage3}").into())
    } else {
        Err(Wrong::Usage)
    }
}

fn number(word: &str) -> Result<f64, String> {
    let x = word.parse().ok().filter(|x: &f64| x.is_finite());
    x.ok_or_else(|| format!("{word:?} is not a number"))
}

fn numbers<T: std::str::FromStr>(text: &str) -> Result<Vec<T>, String> {
    let read = |word: &str| {
        word.parse()
            .map_err(|_| format!("{word:?} is not a number"))
    };
    text.split_whitespace().map(read).collect()
}

/// Amounts of chips: numbers, none below 0.
fn chips(text: &str) -> Result<Vec<f64>, String> {
    (text.split_whitespace())
        .map(|word| match number(word)? {
            x if x < 0.0 => Err(format!("{word} is below 0")),
            x => Ok(x + 0.0),
        })
        .collect()
}

fn above_zero(x: f64, what: &str) -> Result<f64, String> {
    if !x.is_finite() {
        Err(format!("{what} must be finite"))
    } else if x > 0.0 {
        Ok(x)
    } else {
        Err(format!("{what} must be above 0"))
    }
}

/// `5%`, `5` and `0.05` are five percent: a number with the sign or above 1 is
/// a percentage, any other a fraction, as the weights in a range's text.
fn share(word: &str) -> Result<f64, String> {
    match word.strip_suffix('%') {
        Some(percent) => Ok(number(percent)? / 100.0),
        None => number(word).map(|x| if x > 1.0 { x / 100.0 } else { x }),
    }
}

/// At most six decimals, so that a third of 100 has an id that can be typed.
fn round(x: f64) -> f64 {
    if !x.is_finite() || x.abs() >= 1e15 {
        x
    } else {
        (x * 1e6).round() / 1e6 + 0.0
    }
}

/// `text` without the quotes around it, if it has any.
fn unquoted(text: &str) -> &str {
    let inside = text.strip_prefix('"').and_then(|t| t.strip_suffix('"'));
    inside.unwrap_or(text)
}

/// The path of a save and what comes after it. Only quotes let spaces into a
/// path: without them a slip in `full` would pass for a part of the name.
fn file_path(text: &str) -> Result<(&str, &str), Wrong> {
    let (path, rest) = match text.strip_prefix('"') {
        Some(text) => text.split_once('"').ok_or(Wrong::Usage)?,
        None => cut(text),
    };
    match path.is_empty() {
        true => Err(Wrong::Usage),
        false => Ok((path, rest.trim_start())),
    }
}

fn panic_text(panic: &(dyn Any + Send)) -> &str {
    let text = panic.downcast_ref::<String>().map(String::as_str);
    text.or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("no message")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crashed_solve_is_reported_and_the_session_goes_on() {
        let mut session = UpiSession::new(UpiOptions::default());
        session.run = Some(Run {
            worker: std::thread::spawn(|| -> Game { panic!("out\nof luck") }),
            stop: Arc::default(),
            endless: false,
        });
        let mut answer = |line: &str| {
            let mut out = Vec::new();
            session.execute(line, &mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        let crashed = "ERROR: the solve crashed and its tree is gone: out of luck\nEND\n";
        for line in ["wait_for_solver", "stop", "calc_results", "go"] {
            assert_eq!(answer(line), crashed, "{line}");
        }
        assert_eq!(answer("free_tree"), "free_tree ok!\nEND\n");
        assert_eq!(answer("go"), format!("ERROR: {NO_TREE}\nEND\n"));
    }

    #[test]
    fn gpu_mode_and_small_spot_cutoff() {
        assert_eq!(gpu_mode_from(Some("0")), GpuMode::Off);
        assert_eq!(gpu_mode_from(Some("1")), GpuMode::Force);
        assert_eq!(gpu_mode_from(None), GpuMode::Auto);
        assert_eq!(gpu_mode_from(Some("auto")), GpuMode::Auto);

        let mut cfg = SpotConfig {
            board: "Th9h2c4c5d".to_string(),
            range_oop: "AA,KK".to_string(),
            range_ip: "QQ,JJ".to_string(),
            tree: TreeConfig {
                starting_pot: 20.0,
                effective_stack: 40.0,
                ..Default::default()
            },
        };
        cfg.tree.oop[2].bet = parse_sizes("50").unwrap();
        let solver = Solver::with_storage(Arc::new(Spot::new(cfg).unwrap()), Storage::Compressed);
        let goal = Goal {
            percent: 0.3,
            rounds: Some(200),
            time: None,
        };
        assert!(solver.work_per_round() < CARD_PAYS_2.round);
        assert!(!worth_gpu(&solver, &goal));
    }

    #[test]
    fn mid_solve_offload_failure_falls_back_cleanly_to_cpu() {
        struct FailingDevice {
            inner: Solver,
            fail_at: u32,
            checkpoint_at: u32,
            sync_after_fail: bool,
            failed: bool,
        }
        impl OffloadDevice<Solver> for FailingDevice {
            fn iteration(&self) -> u32 {
                self.inner.iteration
            }
            fn iterate(&mut self) -> Result<(), String> {
                if self.inner.iteration >= self.fail_at {
                    // Model `GpuSolver::iterate`, which bumps `iteration` before
                    // completing both sweeps so a failed round leaves torn state.
                    self.inner.iteration += 1;
                    self.failed = true;
                    return Err("simulated device loss".into());
                }
                self.inner.iterate();
                Ok(())
            }
            fn exploitability(&mut self, _solver: &Solver) -> Result<f64, String> {
                Ok(self.inner.exploitability())
            }
            fn synchronize(&self) -> Result<(), String> {
                Ok(())
            }
            fn sync_to_cpu(&mut self, solver: &mut Solver) -> Result<(), String> {
                if self.failed {
                    self.sync_after_fail = true;
                    return Err("must not sync torn device state".into());
                }
                let src = &self.inner;
                solver.regrets = [src.regrets[0].duplicate(), src.regrets[1].duplicate()];
                solver.strat = [src.strat[0].duplicate(), src.strat[1].duplicate()];
                solver.iteration = src.iteration;
                solver.average_epoch = src.average_epoch;
                Ok(())
            }
        }

        let mut cfg = SpotConfig {
            board: "Th9h2c4c".to_string(),
            range_oop: "AA,KK,QJs".to_string(),
            range_ip: "JJ,TT,AQs".to_string(),
            tree: TreeConfig {
                starting_pot: 20.0,
                effective_stack: 60.0,
                ..Default::default()
            },
        };
        cfg.tree.oop[1].bet = parse_sizes("50").unwrap();
        cfg.tree.ip[1].bet = parse_sizes("50").unwrap();
        cfg.tree.oop[2].bet = parse_sizes("75").unwrap();
        let spot = Arc::new(Spot::new(cfg).unwrap());

        let mut reference = Solver::with_storage(spot.clone(), Storage::F32);
        for _ in 0..12 {
            reference.iterate();
        }
        let ref_gap = reference.exploitability();

        let mut game = Game {
            engine: Engine::Hu(Solver::with_storage(spot.clone(), Storage::F32)),
            gap: None,
        };
        let mut dev = FailingDevice {
            inner: Solver::with_storage(spot.clone(), Storage::F32),
            fail_at: 8,
            checkpoint_at: 5,
            sync_after_fail: false,
            failed: false,
        };
        // Pre-seed a coherent checkpoint at round 5 to model periodic sync.
        for _ in 0..dev.checkpoint_at {
            dev.inner.iterate();
        }
        let Engine::Hu(solver) = &mut game.engine else {
            unreachable!()
        };
        dev.sync_to_cpu(solver).unwrap();
        assert_eq!(solver.iteration, 5);

        let goal = Goal {
            percent: 0.0,
            rounds: Some(12),
            time: None,
        };
        let mut checks = CheckPlan::postflop(0, 0.0);
        let stopped = || false;
        let outcome = run_offload_or_fallback(
            &mut dev,
            solver,
            &mut game.gap,
            20.0,
            &goal,
            12,
            None,
            &mut checks,
            &stopped,
        );
        assert_eq!(outcome, Offload::Fallback);
        assert!(
            !dev.sync_after_fail,
            "fallback must not download torn device arenas after a mid-solve error"
        );
        assert_eq!(solver.iteration, 5);
        assert!(game.gap.is_none());

        solve_cpu(
            solver,
            &mut game.gap,
            &goal,
            20.0,
            12,
            &mut checks,
            &stopped,
        );
        assert_eq!(solver.iteration, 12);
        assert!((solver.exploitability() - ref_gap).abs() < 1e-9);
    }

    /// A card that is lost while it copies its answer back leaves some of the
    /// four arrays new and the others as they were. The processor goes on from
    /// that as from any start: to an accuracy it needs about as many rounds as
    /// from the last whole copy, and what it reports is measured on what it
    /// holds. (After a set number of rounds it can be ahead or behind.)
    #[test]
    fn a_solve_goes_on_after_a_copy_that_breaks_off() {
        struct Lost {
            inner: Solver,
            arrays: usize,
        }
        impl OffloadDevice<Solver> for Lost {
            fn iteration(&self) -> u32 {
                self.inner.iteration
            }
            fn iterate(&mut self) -> Result<(), String> {
                self.inner.iterate();
                Ok(())
            }
            fn exploitability(&mut self, _: &Solver) -> Result<f64, String> {
                Ok(self.inner.exploitability())
            }
            fn synchronize(&self) -> Result<(), String> {
                Ok(())
            }
            // in the order of `GpuSolver::sync_to_cpu`
            fn sync_to_cpu(&mut self, solver: &mut Solver) -> Result<(), String> {
                for k in 0..self.arrays {
                    let p = k / 2;
                    match k % 2 {
                        0 => solver.regrets[p] = self.inner.regrets[p].duplicate(),
                        _ => solver.strat[p] = self.inner.strat[p].duplicate(),
                    }
                }
                Err("lost".into())
            }
        }
        let mut cfg = SpotConfig {
            board: "Ks7s2d9h".to_string(),
            range_oop: "99+,AJs+,KQs,QJs,AQo+".to_string(),
            range_ip: "66-JJ,ATs+,KTs+,QJs,JTs,T9s,AJo+,KQo".to_string(),
            tree: TreeConfig {
                starting_pot: 60.0,
                effective_stack: 200.0,
                ..Default::default()
            },
        };
        for street in 1..3 {
            for side in [&mut cfg.tree.oop, &mut cfg.tree.ip] {
                side[street].bet = parse_sizes("50 100").unwrap();
                side[street].raise = parse_sizes("60").unwrap();
            }
        }
        let spot = Arc::new(Spot::new(cfg).unwrap());
        let fresh = || Solver::with_storage(spot.clone(), Storage::Compressed);
        let goal = |percent, rounds| Goal {
            percent,
            rounds,
            time: None,
        };
        // the last whole copy is of round 30, the card is lost at round 90
        let rounds: Vec<u32> = (0..4)
            .map(|arrays| {
                let mut game = Game {
                    engine: Engine::Hu(fresh()),
                    gap: None,
                };
                let Engine::Hu(solver) = &mut game.engine else {
                    unreachable!()
                };
                let mut lost = Lost {
                    inner: fresh(),
                    arrays,
                };
                for _ in 0..30 {
                    solver.iterate();
                    lost.inner.iterate();
                }
                let mut checks = CheckPlan::postflop(30, 0.0);
                let outcome = run_offload_or_fallback(
                    &mut lost,
                    solver,
                    &mut game.gap,
                    60.0,
                    &goal(0.0, Some(60)),
                    90,
                    None,
                    &mut checks,
                    &|| false,
                );
                assert_eq!(outcome, Offload::Fallback);
                assert_eq!((solver.iteration, game.gap), (30, None));
                let mut checks = CheckPlan::postflop(30, 0.3);
                solve_cpu(
                    solver,
                    &mut game.gap,
                    &goal(0.3, None),
                    60.0,
                    u32::MAX,
                    &mut checks,
                    &|| false,
                );
                let told = game.gap.unwrap();
                assert!((told - solver.exploitability()).abs() < 1e-9);
                assert!(told / 60.0 * 100.0 <= 0.3);
                solver.iteration
            })
            .collect();
        assert!(rounds.iter().all(|r| *r <= rounds[0] + 20), "{rounds:?}");
    }

    #[test]
    fn mid_solve_offload_failure_falls_back_cleanly_to_cpu_three_way() {
        struct FailingMwDevice {
            inner: MwSolver,
            fail_at: u32,
            sync_after_fail: bool,
            failed: bool,
        }
        impl OffloadDevice<MwSolver> for FailingMwDevice {
            fn iteration(&self) -> u32 {
                self.inner.iteration
            }
            fn iterate(&mut self) -> Result<(), String> {
                if self.inner.iteration >= self.fail_at {
                    self.inner.iteration += 1;
                    self.failed = true;
                    return Err("simulated 3-way device loss".into());
                }
                self.inner.iterate();
                Ok(())
            }
            fn exploitability(&mut self, _solver: &MwSolver) -> Result<f64, String> {
                let (_, gaps) = self.inner.exploitability();
                Ok(gaps.iter().sum::<f64>() / multiway::NP as f64)
            }
            fn synchronize(&self) -> Result<(), String> {
                Ok(())
            }
            fn sync_to_cpu(&mut self, solver: &mut MwSolver) -> Result<(), String> {
                if self.failed {
                    self.sync_after_fail = true;
                    return Err("must not sync torn device state".into());
                }
                for p in 0..multiway::NP {
                    solver.regrets[p] = self.inner.regrets[p].duplicate();
                    solver.strat[p] = self.inner.strat[p].duplicate();
                }
                solver.iteration = self.inner.iteration;
                Ok(())
            }
        }

        let cfg = MwSpotConfig {
            board: "Ks9d4c2h8d".to_string(),
            ranges: ["AA,KK".into(), "QQ,JJ".into(), "TT,AKs".into()],
            tree: MwTreeConfig::uniform(20.0, 40.0, &parse_sizes("50").unwrap(), &[]),
            seats: None,
        };
        let spot = Arc::new(MwSpot::new(cfg).unwrap());
        let goal = Goal {
            percent: 0.0,
            rounds: Some(12),
            time: None,
        };
        let small_check = MwSolver::new(spot.clone(), Storage::Compressed);
        assert!(small_check.work_per_round() < CARD_PAYS_3.round);
        assert!(!worth_gpu(&small_check, &goal));

        let mut reference = MwSolver::new(spot.clone(), Storage::F32);
        for _ in 0..12 {
            reference.iterate();
        }
        let (_, ref_gaps) = reference.exploitability();
        let ref_gap = ref_gaps.iter().sum::<f64>() / multiway::NP as f64;

        let mut solver = MwSolver::new(spot.clone(), Storage::F32);
        let mut gap = None;
        let mut dev = FailingMwDevice {
            inner: MwSolver::new(spot.clone(), Storage::F32),
            fail_at: 8,
            sync_after_fail: false,
            failed: false,
        };
        for _ in 0..5 {
            dev.inner.iterate();
        }
        dev.sync_to_cpu(&mut solver).unwrap();
        assert_eq!(solver.iteration, 5);

        let mut checks = CheckPlan::postflop(0, 0.0);
        let stopped = || false;
        let outcome = run_offload_or_fallback(
            &mut dev,
            &mut solver,
            &mut gap,
            20.0,
            &goal,
            12,
            None,
            &mut checks,
            &stopped,
        );
        assert_eq!(outcome, Offload::Fallback);
        assert!(!dev.sync_after_fail);
        assert_eq!(solver.iteration, 5);
        assert!(gap.is_none());

        solve_cpu(
            &mut solver,
            &mut gap,
            &goal,
            20.0,
            12,
            &mut checks,
            &stopped,
        );
        assert_eq!(solver.iteration, 12);
        let (_, got_gaps) = solver.exploitability();
        let got_gap = got_gaps.iter().sum::<f64>() / multiway::NP as f64;
        assert!(
            ref_gap > 0.0,
            "expected positive exploitability at 12 rounds"
        );
        assert!((got_gap - ref_gap).abs() < 1e-9);
    }
}
