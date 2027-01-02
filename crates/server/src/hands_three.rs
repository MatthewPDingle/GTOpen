//! My Hands: a flop that three players saw.
//!
//! The steps are those of a flop with two players (`hands.rs`): set it up,
//! solve it, walk the hand through it. Two things differ.
//!
//! **The betting.** Three players make the same bet sizes into a game many
//! times as big: in a wide single-raised pot the sizes a two-player flop is
//! checked with would take a good card ten minutes. So the page sends several
//! menus, the widest first, every one with the hand's own bets and raises on
//! it, and `choose` takes the widest that is solved in a few minutes here. It
//! measures the sizes before anything is built (`MwSpot::measure`).
//!
//! **What is kept.** The same decisions, and nothing for SHARE SOLVES. WHY goes
//! by what the two others do, not by what they hold: the splits (`whys`) are
//! those Browse gets for three players, with the user's hand alone in each
//! (`why_three::of_hand`), and `why` is null. A check from before WHY was kept
//! has no `why` and empty `whys`: the page goes by that. SIZES is there on a
//! river that one of the three has folded before; a check from before it was
//! kept has a null there.

use solver::multiway::{
    query::{prices, strategy_view},
    MwSize, MwSolver, MwSpot, MwSpotConfig, NP,
};

use super::*;
use crate::{
    multiway_api::{shared_sizes, spot_config, MwSpotRequest, SizeRow},
    river_sizes::{compare_from, Reach},
    why_three,
};

/// One hand with a flop of three.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Job3 {
    pub(super) id: String,
    three: Three,
    /// The user's seat after the flop, 0 (first to act) to 2, as in the steps.
    pub(super) hero: usize,
    combo: String,
    steps: Vec<Step>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Three {
    /// Its own bet sizes are not read: they come from the menus.
    spot: MwSpotRequest,
    menus: Vec<Menu>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Menu {
    /// Every player's sizes on the flop, the turn and the river.
    sizes: [Vec<SizeRow>; NP],
    max_raises: u8,
}

/// More menus than this is no menu to choose from.
const MOST_MENUS: usize = 12;
/// The most work (`MwSize::swept`) a wider menu may cost on a graphics card:
/// about a minute and a half on a 5090 (0.6 ns a round for each, 60 rounds or
/// so). At 4 billion small pots with deep stacks took four to eight minutes.
const CARD_WORK: u64 = 2_500_000_000;
/// ... and what the narrowest menu may still cost.
const CARD_MOST: u64 = 8_000_000_000;
/// The same two on the processor, for each thread that solves: about three
/// and ten minutes on an M1 Max (a thread takes 30 to 45 ns a round for each, 80
/// to 130 rounds).
const CPU_WORK: u64 = 25_000_000;
const CPU_MOST: u64 = 200_000_000;
/// A solve stops at this accuracy (% of the pot) or at the check's own, the
/// coarser of the two: three players' small losses are close calls anyway.
const TARGET: f64 = 0.5;
/// Rounds a flop is solved on after a play the solve hardly makes, at most.
/// What that play earns stood still after 30 to 50.
const ASIDE_MOST: u32 = 60;
/// The betting of one runout may have this many nodes at most. A menu that
/// has more is far past `CARD_MOST`.
const RUNOUT_NODES: usize = 2_000_000;

impl Menu {
    fn config(&self, spot: &MwSpotRequest) -> Result<MwSpotConfig, String> {
        let mut config = spot_config(spot)?;
        for (sizing, rows) in config.tree.sizing.iter_mut().zip(&self.sizes) {
            *sizing = shared_sizes(rows)?;
        }
        config.tree.max_raises = self.max_raises;
        Ok(config)
    }
}

/// `CPU_WORK` and `CPU_MOST` on this many threads.
fn on_threads(threads: usize) -> (u64, u64) {
    (CPU_WORK * threads as u64, CPU_MOST * threads as u64)
}

/// Memory (MB) of a solve and its tree in the computer's own memory, with
/// `bytes` for each action of each hand: 8 in full numbers, 4 in small ones.
fn host_mb(size: &MwSize, bytes: f64) -> f64 {
    (size.entries as f64 * bytes + size.nodes as f64 * 250.0) / 1e6
}

/// The menu a flop is solved with here.
struct Choice {
    /// Its place among the job's menus.
    menu: usize,
    config: MwSpotConfig,
    size: MwSize,
}

/// The widest menu whose solve fits this computer: its memory, and a few
/// minutes of its graphics card (`card_mb` free) or its processor (`threads`).
/// The narrowest when none does, if that is within reach at all.
fn choose(
    three: &Three,
    cap_mb: f64,
    card_mb: Option<f64>,
    threads: usize,
) -> Result<Choice, String> {
    let (wanted, most) = match card_mb {
        // (held whole in 16-bit numbers, with what the card needs beside them)
        Some(mb) => (CARD_WORK.min((mb * 1e6 / 4.6) as u64), CARD_MOST),
        None => on_threads(threads),
    };
    let mut narrowest: Option<Choice> = None;
    for (menu, sizes) in three.menus.iter().enumerate() {
        let config = sizes.config(&three.spot)?;
        let size = match MwSpot::measure(&config, Some(RUNOUT_NODES)) {
            Ok(size) => size,
            Err(_) if menu + 1 < three.menus.len() => continue,
            Err(why) => return Err(why),
        };
        let here = Choice { menu, config, size };
        if size.swept <= wanted && host_mb(&size, 4.0) <= cap_mb {
            return Ok(here);
        }
        if narrowest.as_ref().is_none_or(|n| size.swept < n.size.swept) {
            narrowest = Some(here);
        }
    }
    let least = narrowest.ok_or("no bet sizes were sent")?;
    if least.size.swept > most {
        return Err(match card_mb {
            Some(_) => "With three players this flop is too big to solve, even with few bet sizes.",
            None => "With three players this flop is too big for the processor. It takes a graphics card.",
        }
        .into());
    }
    let need = host_mb(&least.size, 4.0);
    if need > cap_mb {
        return Err(format!(
            "This flop needs about {} of memory, and {} are free for it. Close other programs, then check this flop again.",
            gb_needed(need),
            gb_free(cap_mb)
        ));
    }
    Ok(least)
}

impl Job3 {
    /// What its solve costs, in the unit of a two-player flop's size (the
    /// graphics card estimate, MB): a number of three players takes about ten
    /// times as long as one of two. 0 for a flop that cannot be solved here.
    pub(super) fn cost(&self, cap_mb: f64, card_mb: Option<f64>) -> f64 {
        choose(&self.three, cap_mb, card_mb, rayon::current_num_threads())
            .map_or(0.0, |c| c.size.swept as f64 * 80.0 / 1e6)
    }

    pub(super) fn check(&self) -> Result<(), String> {
        if self.hero >= NP {
            return Err("hero must be 0, 1 or 2".into());
        }
        let menus = &self.three.menus;
        if menus.is_empty() || menus.len() > MOST_MENUS {
            return Err(format!("send 1 to {MOST_MENUS} menus of bet sizes"));
        }
        for menu in menus {
            menu.config(&self.three.spot)?;
        }
        let spot = spot_config(&self.three.spot)?;
        for range in &spot.ranges {
            if Range::parse(range)?.weights.iter().all(|w| *w <= 0.0) {
                return Err("a player's range is empty".into());
            }
        }
        check_cards(&spot.board, &self.combo, &self.steps, NP)
    }
}

/// A flop of three, ready to be solved or (`solved`) to be walked.
pub(super) struct Flop3<'a> {
    // before `_room`: the memory is free before the claim on it is
    solver: MwSolver,
    ready: Ready,
    menu: usize,
    needs: Needs,
    seconds: f64,
    solved: Option<(u32, f64, &'static str)>,
    _room: Option<pipeline::Claim<'a>>,
}

/// What a solve asks of the computer.
#[derive(Clone, Copy)]
struct Needs {
    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    swept: u64,
    /// The least memory of the graphics card (MB) it can be solved in.
    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    card_mb: f64,
    /// There is memory here for the answer in full numbers.
    #[cfg_attr(not(feature = "card"), allow(dead_code))]
    full: bool,
}

/// The processor's part of the solve's start on the card, worked out ahead.
#[derive(Default)]
struct Ready {
    #[cfg(feature = "card")]
    card: Option<solver::multiway::gpu::MwGpuReady>,
}

pub(super) fn set_up<'a>(check: &Check<'a>, job: &Job3) -> Result<Flop3<'a>, JobErr> {
    if check.stop.load(Ordering::Relaxed) {
        return Err(JobErr::Stopped);
    }
    let card_mb = check
        .batch
        .map_or_else(batch_card_mb, |(_, card)| card.budget_mb());
    let cap_mb = check.cap_mb;
    let threads = rayon::current_num_threads();
    let Choice { menu, config, size } =
        choose(&job.three, cap_mb, card_mb, threads).map_err(JobErr::Failed)?;
    let in_full = host_mb(&size, 8.0);
    let full = in_full <= cap_mb;
    let room = check.batch.map(|(room, _)| {
        let need = if full { in_full } else { host_mb(&size, 4.0) };
        room.claim(need, cap_mb)
    });
    let spot = MwSpot::new(config).map_err(JobErr::Failed)?;
    #[cfg(feature = "card")]
    let least_mb = {
        let algo = solver::Algorithm::Dcfr;
        solver::multiway::gpu::estimate_with_small(&spot, algo).2 as f64 / 1e6
    };
    #[cfg(not(feature = "card"))]
    let least_mb = 0.0;
    // (untouched arenas cost nothing, in these numbers)
    let solver = MwSolver::new(Arc::new(spot), Storage::Compressed);
    let ready = Ready {
        #[cfg(feature = "card")]
        card: {
            // a first pass works its own out
            let plain = solver::first_pass::Plan::of_three(&solver, target(check)).is_none();
            let usable = card_mb.is_some() && plain;
            usable
                .then(|| solver::multiway::gpu::MwGpuReady::of(&solver.spot, true).ok())
                .flatten()
        },
    };
    Ok(Flop3 {
        solver,
        ready,
        menu,
        needs: Needs {
            swept: size.swept,
            card_mb: least_mb,
            full,
        },
        seconds: 0.0,
        solved: None,
        _room: room,
    })
}

pub(super) fn solve<'a>(check: &Check<'a>, mut flop: Flop3<'a>) -> Result<Flop3<'a>, JobErr> {
    let t0 = std::time::Instant::now();
    let ready = std::mem::take(&mut flop.ready);
    let goal = Goal {
        rounds: check.max_iterations,
        target: target(check),
    };
    let done = solve_to(check, flop.needs, flop.solver, ready, goal, check.seen)?;
    Ok(Flop3 {
        solver: done.solver,
        ready: Ready::default(),
        solved: Some((done.rounds, done.pct, done.engine)),
        seconds: t0.elapsed().as_secs_f64(),
        ..flop
    })
}

pub(super) fn target(check: &Check) -> f64 {
    check.target.max(TARGET)
}

/// When a solve is done: its accuracy (% of the pot), or this many rounds.
#[derive(Clone, Copy)]
struct Goal {
    rounds: u32,
    target: f64,
}

struct Done {
    solver: MwSolver,
    rounds: u32,
    pct: f64,
    engine: &'static str,
}

/// Solve on from where `solver` stands, on the graphics card if there is one.
/// It takes the solver and gives back the solved one: in between, only the
/// card holds the numbers, which are too many to have twice. `seen` hears each
/// accuracy check: the round and how close it is (% of the pot).
fn solve_to(
    check: &Check,
    needs: Needs,
    solver: MwSolver,
    ready: Ready,
    goal: Goal,
    seen: &dyn Fn(u32, f64),
) -> Result<Done, JobErr> {
    #[cfg(not(feature = "card"))]
    let _ = ready;
    #[cfg(feature = "card")]
    let solver = if gpu_enabled() {
        let (spot, fresh) = (solver.spot.clone(), solver.iteration == 0);
        let (why, left) = match on_card(check, needs, solver, ready, goal, seen) {
            OnCard::Done(done) => return Ok(done),
            OnCard::Stopped => return Err(JobErr::Stopped),
            OnCard::Failed(why, left) => (why, left),
        };
        if check.gpu_only {
            return Err(match for_two_only() {
                // (the hands of two go on)
                true => JobErr::Left(format!(
                    "The graphics card could not take this flop of three players: {why}."
                )),
                false => card_verdict(needs.card_mb, card_mb(), &why),
            });
        }
        if needs.swept > on_threads(rayon::current_num_threads()).1 {
            return Err(JobErr::Failed(format!(
                "The graphics card did not solve this flop, and with three players it is too big for the processor ({why})."
            )));
        }
        println!(
            "hands: no GPU solve of {} ({why}); solving on CPU",
            spot.config.board
        );
        match left {
            Some(solver) => solver,
            None if fresh => MwSolver::new(spot, Storage::Compressed),
            None => {
                return Err(JobErr::Failed(format!(
                    "The graphics card stopped in the middle of this hand ({why})."
                )))
            }
        }
    } else {
        solver
    };
    if check.gpu_only {
        return Err(card_verdict(needs.card_mb, card_mb(), "it is switched off"));
    }
    on_processor(check, solver, goal, seen)
}

/// Whether an AMD card got three players wrong, in small numbers or in all, and
/// two right.
#[cfg(feature = "card")]
fn for_two_only() -> bool {
    use solver::device::{refused, refused_three, small_three_refused};
    refused().is_none() && (refused_three().is_some() || small_three_refused().is_some())
}

fn on_processor(
    check: &Check,
    mut solver: MwSolver,
    goal: Goal,
    seen: &dyn Fn(u32, f64),
) -> Result<Done, JobErr> {
    // a round of a big flop takes many seconds: STOP does not wait for its end
    let stopped = || check.stop.load(Ordering::Relaxed);
    let base = solver.iteration;
    let mut plan = CheckPlan::postflop(base, goal.target);
    loop {
        if !solver.iterate_until(&stopped) {
            return Err(JobErr::Stopped);
        }
        let last = solver.iteration - base >= goal.rounds;
        if plan.due(solver.iteration) || last {
            let Some(now) = solver.progress_until(0.0, &stopped) else {
                return Err(JobErr::Stopped);
            };
            let pct = now.exploit_pct_pot;
            plan.measured(solver.iteration, pct);
            seen(solver.iteration, pct);
            if pct <= goal.target || last {
                return Ok(Done {
                    rounds: solver.iteration - base,
                    solver,
                    pct,
                    engine: "cpu",
                });
            }
        }
    }
}

#[cfg(feature = "card")]
enum OnCard {
    Done(Done),
    Stopped,
    /// Why, and the solver as it was if it is still here.
    Failed(String, Option<MwSolver>),
}

#[cfg(feature = "card")]
fn on_card(
    check: &Check,
    needs: Needs,
    solver: MwSolver,
    ready: Ready,
    goal: Goal,
    seen: &dyn Fn(u32, f64),
) -> OnCard {
    use solver::multiway::gpu::{MwGpuOptions, MwGpuSolver, SmallNumbers};
    if let Err(why) = solver::gpu::ensure_cuda() {
        return OnCard::Failed(why, Some(solver));
    }
    // (asked first: nothing is planned for a card that is not used)
    if let Some(why) = solver::device::refused_three() {
        return OnCard::Failed(why, Some(solver));
    }
    let stopped = || check.stop.load(Ordering::Relaxed);
    let budget_bytes = gpu_manual_mb().map(|mb| mb.saturating_mul(1_000_000));
    let (solver, ready) = match first_pass(check, &solver, goal.target, budget_bytes) {
        Some((warm, ready)) => (warm, Some(ready)),
        None => (solver, ready.card),
    };
    if stopped() {
        return OnCard::Stopped;
    }
    let options = MwGpuOptions {
        // the answer comes back in the card's numbers
        storage: (!needs.full).then_some(Storage::Compressed),
        budget_bytes,
        small: SmallNumbers::ToFit,
        ..Default::default()
    };
    let mut card = match MwGpuSolver::from_solver_ready(&solver, &options, ready) {
        Ok(card) => card,
        Err(why) => return OnCard::Failed(why, Some(solver)),
    };
    drop(solver);
    let base = card.iteration;
    let mut plan = CheckPlan::postflop(base, goal.target);
    let mut run = || -> Result<Option<Done>, String> {
        loop {
            if !card.iterate_until(&stopped)? {
                return Ok(None);
            }
            let last = card.iteration - base >= goal.rounds;
            if !plan.due(card.iteration) && !last {
                continue;
            }
            let Some(now) = card.progress_until(0.0, Some(&stopped))? else {
                return Ok(None);
            };
            let pct = now.exploit_pct_pot;
            plan.measured(card.iteration, pct);
            seen(card.iteration, pct);
            if pct <= goal.target || last {
                return Ok(Some(Done {
                    solver: card.to_cpu()?,
                    rounds: card.iteration - base,
                    pct,
                    engine: "gpu",
                }));
            }
        }
    };
    match run() {
        Ok(Some(done)) => OnCard::Done(done),
        Ok(None) => OnCard::Stopped,
        Err(why) => OnCard::Failed(why, None),
    }
}

/// The quick first pass of a big flop (`solver::first_pass`), as every solve
/// of three players starts with one. Without it the solve starts from nothing.
#[cfg(feature = "card")]
fn first_pass(
    check: &Check,
    solver: &MwSolver,
    target: f64,
    budget_bytes: Option<u64>,
) -> Option<(MwSolver, solver::multiway::gpu::MwGpuReady)> {
    use solver::first_pass::{MwFirstPass, Plan};
    let plan = Plan::of_three(solver, target)?;
    let mut pass = MwFirstPass::new(solver, plan, budget_bytes).ok()?;
    while pass.round().ok()? {
        if check.stop.load(Ordering::Relaxed) {
            return None;
        }
    }
    pass.hand_over().ok()
}

/// WHY for the user's decision at `path`: the action they chose against every
/// other one, for their own cards (`hand`, by its place in the range), read
/// while the flop's solve is still here. An action the range hardly makes has
/// no solved line to read and is left out, as with two players (`whys_of`).
fn whys(
    check: &Check,
    solver: &MwSolver,
    path: &[PathStep],
    (actions, freqs): (&[solver::query::ActionView], &[f64]),
    chosen: usize,
    hand: usize,
) -> Result<Vec<serde_json::Value>, JobErr> {
    let kinds = why_three::kinds(solver, path).map_err(JobErr::Failed)?;
    let mut out = Vec::new();
    for [base, target] in why_three::against_others(actions, freqs, chosen) {
        if check.stop.load(Ordering::Relaxed) {
            return Err(JobErr::Stopped);
        }
        let plan = solver
            .reasons_plan(path, Some(base), Some(target))
            .map_err(JobErr::Failed)?
            .for_hand(hand);
        let mut acc = solver.reasons_acc(&plan, &kinds).map_err(JobErr::Failed)?;
        solver.reasons_step(&plan, 0..plan.len(), &mut acc);
        out.extend(why_three::of_hand(&solver.reasons_finish(&plan, acc), 0));
    }
    Ok(out)
}

/// The decision at `path`, which one of the three has folded before, as the
/// start of a spot of two players (for SIZES, `river_sizes::compare_from`): who
/// the two are, the spot, and what each brings there.
///
/// The player who folded took two cards along that nobody else can have. A
/// solve of two players has no place for that, so each hand counts by how much
/// of the folded range is left beside it: exact for one hand by itself, and
/// close to it for two together.
fn two_left(
    solver: &MwSolver,
    path: &[PathStep],
) -> Result<([usize; 2], SpotConfig, [Reach; 2]), String> {
    let view = strategy_view(solver, path)?;
    let (cfg, root) = (&solver.spot.tree.config, solver.spot.tree.root_put());
    let gone = view.live.iter().position(|live| !live);
    let gone = gone.ok_or("all three players are in")?;
    let two = [[1, 2], [0, 2], [0, 1]][gone];
    let left = |k: usize| cfg.stacks[k] - (view.put[k] - root);
    let icm = cfg.icm.clone().map(|mut icm| {
        // (it only tells apart players who go out in the same hand)
        icm.before_hand = None;
        icm.behind = Some(two.map(left).to_vec());
        icm.others.push(left(gone));
        if let Some(bounties) = &mut icm.bounties {
            bounties.elsewhere += bounties.seats[gone];
            bounties.seats = two.map(|k| bounties.seats[k]).to_vec();
        }
        icm
    });
    let gains = cfg.side_gains.as_ref();
    let here = SpotConfig {
        board: view.board.concat(),
        // (what the two bring goes beside it)
        range_oop: String::new(),
        range_ip: String::new(),
        tree: TreeConfig {
            starting_pot: view.pot,
            effective_stack: left(two[0]).min(left(two[1])),
            rake_pct: cfg.rake_pct,
            rake_cap: cfg.rake_cap,
            oop: cfg.sizing[two[0]].clone(),
            ip: cfg.sizing[two[1]].clone(),
            icm,
            side_gains: gains.map(|g| two.map(|w| two.map(|p| g[w][p]).to_vec()).to_vec()),
            ..Default::default()
        },
    };
    let cards = |c1: u8, c2: u8| 1u64 << c1 | 1u64 << c2;
    let brings = two.map(|k| {
        let hands = view.players[k].hands.iter();
        hands
            .map(|h| {
                let folded = view.players[gone].hands.iter();
                let beside = folded.filter(|f| cards(f.c1, f.c2) & cards(h.c1, h.c2) == 0);
                let beside: f64 = beside.map(|f| f.reach as f64).sum();
                (h.c1, h.c2, (h.reach as f64 * beside) as f32)
            })
            .collect()
    });
    Ok((two, here, brings))
}

/// Last step: the hand walked through its solved flop, as `read_job` does.
pub(super) fn read(check: &Check, job: &Job3, flop: Flop3) -> Result<serde_json::Value, JobErr> {
    let Flop3 {
        mut solver,
        menu,
        needs,
        seconds,
        solved,
        _room,
        ..
    } = flop;
    let (iterations, solved_to, engine) = solved.expect("solved before it is read");
    let t0 = std::time::Instant::now();
    let cards = solver::cards::parse_cards(&job.combo).map_err(JobErr::Failed)?;
    let &[c1, c2] = &cards[..] else {
        return Err(JobErr::Failed("your cards must be two cards".into()));
    };
    let want = (c1, c2);
    let aside_goal = Goal {
        rounds: ASIDE_MOST,
        target: (solved_to * 0.5).clamp(ASIDE_TARGET.0, ASIDE_TARGET.1),
    };
    let (mut decisions, mut cut) = (Vec::new(), serde_json::Value::Null);
    let mut aside_rounds = 0;
    let mut path: Vec<PathStep> = Vec::new();
    for step in &job.steps {
        if check.stop.load(Ordering::Relaxed) {
            return Err(JobErr::Stopped);
        }
        let (who, action, to) = match step {
            Step::Card { card } => {
                path.push(PathStep::Card { card: card.clone() });
                continue;
            }
            Step::Action { who, action, to } => (*who, action.as_str(), *to),
        };
        // no such place, or nobody to act: the tree ended before the hand did
        // (an all-in the menu rounded to)
        let Ok(at) = solver.decision(&path, job.hero, want) else {
            break;
        };
        let Some(player) = at.player else { break };
        let picked = if player == who {
            pick_action(&at.actions, action, to)
        } else {
            Err("the action does not fit the tree here".into())
        };
        let chosen = match picked {
            Ok(a) => a,
            Err(why) => {
                cut = serde_json::json!({"street": at.street, "who": "tree", "why": why});
                break;
            }
        };
        let kind = at.actions[chosen].kind.as_str();
        let unsolved = at.freqs[chosen] < PLAYED as f64;
        let held = at.held.as_ref();
        if who != job.hero {
            if unsolved {
                // as with two players: no range makes this play, so the user's
                // answer to it has no check, only their equity before it
                // what the user's chips are worth there, when they are next
                path.push(PathStep::Action { index: chosen });
                let next = solver.decision(&path, job.hero, want);
                let prices = match next.is_ok_and(|d| d.player == Some(job.hero)) {
                    true => prices(&solver, &path).map_err(JobErr::Failed)?,
                    false => None,
                };
                cut = serde_json::json!({
                    "street": at.street, "who": "other", "seat": who,
                    "action": at.actions[chosen].label, "freq": at.freqs[chosen],
                    "eq": held.and_then(|h| h.eq),
                    "prices": prices,
                });
                break;
            }
            path.push(PathStep::Action { index: chosen });
            continue;
        }
        let aside = unsolved && kind != "fold";
        if aside {
            solver
                .play_sometimes(&path, chosen)
                .map_err(JobErr::Failed)?;
            // another hand's flop may be on the card: this one takes its turn
            let quiet = |_, _| {};
            let ready = Ready::default();
            let solve_on = || solve_to(check, needs, solver, ready, aside_goal, &quiet);
            let done = match check.batch {
                Some((_, card)) => card.alone(solve_on),
                None => solve_on(),
            }?;
            (solver, aside_rounds) = (done.solver, aside_rounds + done.rounds);
        }
        let evs = solver
            .action_evs(&path, who, want)
            .map_err(JobErr::Failed)?;
        // how often a bet wins the pot at once, where its answer is solved
        let folds = (0..at.actions.len())
            .map(|a| {
                let bets = matches!(at.actions[a].kind.as_str(), "bet" | "raise");
                if !bets || (a != chosen && at.freqs[a] < PLAYED as f64) {
                    return Ok(None);
                }
                solver.all_fold(&path, a, who, want)
            })
            .collect::<Result<Vec<_>, String>>()
            .map_err(JobErr::Failed)?;
        let hands = &solver.spot.hands[who];
        let place = hands.iter().position(|h| same_combo((h.c1, h.c2), want));
        let whys = match place {
            Some(i) => whys(check, &solver, &path, (&at.actions, &at.freqs), chosen, i)?,
            None => Vec::new(),
        };
        // how many are still in, the user among them
        let players = at.live.iter().filter(|&&l| l).count();
        // the river alone, once per bet size, when two are left to play it
        let can_check = at.actions.iter().any(|a| a.kind == "check");
        let sizes = if at.street == 2 && can_check && players == 2 {
            let bet = (action == "bet").then_some(to);
            let compared = two_left(&solver, &path).and_then(|(two, here, brings)| {
                let me = (who == two[1]) as usize;
                compare_from(here, brings, me, want, bet, check.stop)
            });
            match compared {
                Ok(Some(sizes)) => sizes,
                Ok(None) => return Err(JobErr::Stopped),
                // the check does not hang on this
                Err(why) => serde_json::json!({ "none": "failed", "why": why }),
            }
        } else {
            serde_json::Value::Null
        };
        decisions.push(serde_json::json!({
            "street": at.street,
            "board": at.board,
            "pot": at.pot,
            "players": players,
            "actions": at.actions,
            "freqs": at.freqs,
            "mine": held.and_then(|h| h.strategy.clone()),
            "held": held.map_or(0.0, |h| h.arrives),
            "chosen": chosen,
            "evs": evs,
            "loss": loss_of(&evs, &at.freqs, &at.actions, chosen),
            "aside": aside,
            "why": null,
            "whys": whys,
            // (never null on a river of two with a bet to make: that is how
            // the page knows a check from before it was kept)
            "sizes": sizes,
            "eq": held.and_then(|h| h.eq),
            "folds": folds,
            "prices": prices(&solver, &path).map_err(JobErr::Failed)?,
            "path": path,
        }));
        if kind == "fold" {
            break; // the other two play on without the user
        }
        path.push(PathStep::Action { index: chosen });
    }
    Ok(serde_json::json!({
        "ok": true,
        "players": NP,
        "menu": menu,
        "iterations": iterations,
        "exploit_pct": solved_to,
        "engine": engine,
        "seconds": seconds + t0.elapsed().as_secs_f64(),
        "aside_rounds": aside_rounds,
        "decisions": decisions,
        "cut": cut,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::river_sizes;

    /// A small three-way pot: 12 in the middle, 14 behind.
    fn hand(steps: serde_json::Value, hero: usize, combo: &str) -> serde_json::Value {
        let sizes = |bet: &str, raise: &str| {
            let row = serde_json::json!({"bet": bet, "raise": raise});
            serde_json::json!(vec![vec![row; 3]; 3])
        };
        serde_json::json!({
            "id": "h1", "hero": hero, "combo": combo, "steps": steps,
            "three": {
                "spot": {
                    "board": "Ks7d2c",
                    "ranges": ["AA,KQs,QJs,77", "KK,AKs,JTs,99", "AKo,QQ,T9s,22"],
                    "starting_pot": 12.0, "stacks": [14.0, 14.0, 14.0], "sizes": [],
                    "seats": ["SB", "BB", "BTN"],
                },
                "menus": [
                    {"sizes": sizes("33 75", "60"), "max_raises": 2},
                    {"sizes": sizes("75", ""), "max_raises": 1},
                ],
            },
        })
    }

    fn job(steps: serde_json::Value, hero: usize, combo: &str) -> Job3 {
        serde_json::from_value(hand(steps, hero, combo)).unwrap()
    }

    fn step(who: usize, action: &str, to: f64) -> serde_json::Value {
        serde_json::json!({"kind": "action", "who": who, "action": action, "to": to})
    }

    /// The hand solved with its narrow menu, and read.
    fn checked(job: &Job3) -> Result<serde_json::Value, JobErr> {
        let goal = Goal {
            rounds: 60,
            target: 1.0,
        };
        checked_to(job, goal)
    }

    fn checked_to(job: &Job3, goal: Goal) -> Result<serde_json::Value, JobErr> {
        let mut job = job.clone();
        job.three.menus.remove(0);
        let (stop, share) = (AtomicBool::new(false), share::ShareState::default());
        let check = Check {
            stop: &stop,
            max_iterations: 60,
            target: 1.0,
            cap_mb: 4000.0,
            gpu_only: false,
            share: &share,
            seen: &|_, _| {},
            batch: None,
        };
        let flop = set_up(&check, &job)?;
        let done = solve_to(
            &check,
            flop.needs,
            flop.solver,
            Ready::default(),
            goal,
            check.seen,
        )?;
        let flop = Flop3 {
            solver: done.solver,
            ready: Ready::default(),
            solved: Some((done.rounds, done.pct, done.engine)),
            ..flop
        };
        read(&check, &job, flop)
    }

    fn done(job: &Job3) -> serde_json::Value {
        match checked(job) {
            Ok(out) => out,
            Err(JobErr::Failed(why)) => panic!("{why}"),
            Err(_) => panic!("not checked"),
        }
    }

    /// WHY of a decision: the user's action against every other one with
    /// solved play behind it, for their two cards alone. The parts of each
    /// split add up to the difference of the two values shown. What the splits
    /// go by: who folds and who stays in.
    fn why_adds_up(d: &serde_json::Value, combo: &str) -> Vec<serde_json::Value> {
        let num = |v: &serde_json::Value| v.as_f64().unwrap_or_else(|| panic!("{v} in {d}"));
        let chosen = d["chosen"].as_u64().unwrap() as usize;
        let solved =
            |a: usize| d["actions"][a]["kind"] == "fold" || num(&d["freqs"][a]) >= PLAYED as f64;
        let others = 0..d["actions"].as_array().unwrap().len();
        let others: Vec<usize> = others.filter(|&a| a != chosen && solved(a)).collect();
        // (there, and null: a check from before WHY was kept has none)
        assert_eq!(d.get("why"), Some(&serde_json::Value::Null));
        let whys = d["whys"].as_array().unwrap();
        assert_eq!(whys.len(), others.len(), "{d}");
        for (w, other) in whys.iter().zip(others) {
            let [base, target] = [chosen.min(other), chosen.max(other)];
            assert_eq!((&w["base"], &w["target"]), (&base.into(), &target.into()));
            let [hand] = &w["hands"].as_array().unwrap()[..] else {
                panic!("one hand: {w}");
            };
            assert_eq!(hand["combo"], combo);
            let parts = hand["groups"].as_array().unwrap();
            assert_eq!(parts.len(), w["groups"].as_array().unwrap().len());
            let sum = |k: &str| parts.iter().map(|g| num(&g[k])).sum::<f64>();
            assert!((sum("often") - 1.0).abs() < 1e-4, "{w}");
            let gap = num(&d["evs"][target]) - num(&d["evs"][base]);
            assert!((sum("gain") - gap).abs() < 2e-3, "{gap}: {w}");
        }
        whys.iter().map(|w| w["groups"].clone()).collect()
    }

    fn way(folds: &[u8], stays: &[u8]) -> serde_json::Value {
        serde_json::json!({"folds": folds, "stays": stays})
    }

    #[test]
    fn every_decision_of_the_user_is_priced_in_a_pot_of_three() {
        let steps = serde_json::json!([
            step(0, "check", 0.0),
            step(1, "bet", 9.0),
            step(2, "fold", 0.0),
            step(0, "call", 9.0),
            {"kind": "card", "card": "3h"},
            step(0, "check", 0.0),
            step(1, "check", 0.0),
            {"kind": "card", "card": "4h"},
            step(0, "check", 0.0),
        ]);
        let out = done(&job(steps, 0, "KhQh"));
        assert_eq!((&out["ok"], &out["players"]), (&true.into(), &3.into()));
        let all = out["decisions"].as_array().unwrap();
        assert!(!all.is_empty(), "{out}");
        assert_eq!(all[0]["players"], 3);
        assert_eq!(all[0]["pot"], 12.0);
        for (i, d) in all.iter().enumerate() {
            let n = d["actions"].as_array().unwrap().len();
            for list in ["freqs", "mine", "evs", "folds"] {
                assert_eq!(d[list].as_array().unwrap().len(), n, "{list} of {i}");
            }
            assert!(d["loss"].as_f64().unwrap() >= 0.0);
            assert!((0.0..=1.0).contains(&d["eq"].as_f64().unwrap()));
            why_adds_up(d, "KhQh");
        }
        // facing the bet, one player has folded: two are left
        if let Some(d) = all.get(1) {
            assert_eq!(d["players"], 2);
            assert_eq!(d["actions"][0]["kind"], "fold");
            assert_eq!(d["evs"][0], 0.0, "a fold is worth nothing");
            // nobody is left to act behind the call: it goes one way
            let ways = serde_json::json!([way(&[], &[1])]);
            assert_eq!(why_adds_up(d, "KhQh")[0], ways);
        }
    }

    /// The user folds the first bet they face: the rest of the hand is played
    /// without them and nothing of it is read.
    #[test]
    fn a_hand_ends_where_the_user_folds() {
        let mut spot = hand(
            serde_json::json!([
                step(0, "check", 0.0),
                step(1, "bet", 9.0),
                step(2, "fold", 0.0),
                step(0, "call", 9.0),
                {"kind": "card", "card": "3h"},
                step(0, "check", 0.0),
            ]),
            2,
            "QsJs",
        );
        // the second player has the hands that bet
        spot["three"]["spot"]["ranges"] =
            serde_json::json!(["KQs,KJs,QQ", "KK,77,AKs", "KQo,JJ,QJs"]);
        let out = done(&serde_json::from_value(spot).unwrap());
        let all = out["decisions"].as_array().unwrap();
        assert_eq!((all.len(), &out["cut"]), (1, &serde_json::Value::Null));
        assert_eq!(
            (&all[0]["chosen"], &all[0]["players"]),
            (&0.into(), &3.into())
        );
        assert_eq!(all[0]["loss"], 0.0, "queen high has nothing to call with");
        // (the first player checked and may still fold to the bet, or call it)
        for ways in why_adds_up(&all[0], "QsJs") {
            assert_eq!(ways.as_array().unwrap().len(), 2, "{ways}");
            assert!(
                ways.as_array().unwrap().contains(&way(&[0], &[1])),
                "{ways}"
            );
        }
    }

    /// Leading 75% into two players with this range is no solved play: it is
    /// solved on for the user, and ends the check when another player does it.
    #[test]
    fn a_line_that_is_not_solved() {
        let mut spot = hand(serde_json::json!([step(0, "bet", 9.0)]), 0, "QhJh");
        // the first player has air only, so they never bet into two sets
        spot["three"]["spot"]["ranges"] = serde_json::json!(["QJs,65s", "KK,77", "AA,22"]);
        let own: Job3 = serde_json::from_value(spot.clone()).unwrap();
        let out = done(&own);
        let d = &out["decisions"][0];
        let taken = d["freqs"][d["chosen"].as_u64().unwrap() as usize].as_f64();
        assert!(taken.unwrap() < PLAYED as f64, "{d}");
        assert_eq!(d["aside"], true);
        assert!(out["aside_rounds"].as_u64().unwrap() > 0);
        assert!(d["loss"].as_f64().unwrap() > 0.5, "{d}");
        // (WHY reads the line that was solved on for it)
        assert_eq!(why_adds_up(d, "QhJh").len(), 1, "{d}");

        spot["hero"] = 2.into();
        spot["combo"] = "AhAd".into();
        let steps = [
            step(0, "bet", 9.0),
            step(1, "fold", 0.0),
            step(2, "call", 9.0),
        ];
        spot["steps"] = serde_json::json!(steps);
        let other: Job3 = serde_json::from_value(spot).unwrap();
        let out = done(&other);
        assert_eq!(out["decisions"].as_array().unwrap().len(), 0);
        assert_eq!(
            (&out["cut"]["who"], &out["cut"]["seat"]),
            (&"other".into(), &0.into())
        );
        assert!(out["cut"]["eq"].as_f64().unwrap() > 0.05, "{}", out["cut"]);
    }

    /// With payouts a decision keeps what its chips are worth: here a call of
    /// the river's all-in, worth the cards' equity of what the pot is worth
    /// less what the call costs. The bet that ends a check keeps it where the
    /// user is next, and nobody else's.
    #[test]
    fn a_tournament_hand_of_three_keeps_what_its_chips_are_worth() {
        let paid = |ranges: [&str; 3], steps: &[serde_json::Value], icm: bool| {
            let mut spot = hand(serde_json::json!(steps), 2, "KhQh");
            let at = &mut spot["three"]["spot"];
            (at["board"], at["ranges"]) = ("Ks7d2c5h9s".into(), serde_json::json!(ranges));
            if icm {
                at["icm"] = serde_json::json!({
                    "payouts": [50.0, 30.0, 20.0], "others": [25.0],
                });
            }
            // all-in or nothing
            let row = serde_json::json!({"bet": "a", "raise": ""});
            let menu = serde_json::json!({"sizes": vec![vec![row; 3]; 3], "max_raises": 1});
            spot["three"]["menus"] = serde_json::json!([menu, menu]);
            done(&serde_json::from_value(spot).unwrap())
        };
        let num = |v: &serde_json::Value| v.as_f64().unwrap_or_else(|| panic!("{v}"));
        let steps = [
            step(0, "bet", 14.0),
            step(1, "fold", 0.0),
            step(2, "call", 14.0),
        ];
        let wide = ["AA,77,JTs,T8s", "QQ,JJ", "KQs,AKs,AQs"];
        let out = paid(wide, &steps, true);
        let d = &out["decisions"][0];
        let prices = &d["prices"];
        assert!(prices["actions"][0].is_null(), "{d}");
        let [cost, worth] = [0, 1].map(|i| num(&prices["actions"][1][i]));
        assert!(cost / worth > 14.0 / 40.0 + 0.01, "{cost} of {worth}: {d}");
        let (is, by) = (num(&d["evs"][1]), num(&d["eq"]) * worth - cost);
        assert!((is - by).abs() < 2e-3, "{is} vs {by}: {d}");
        // the last action was the other player's fold, not the bet
        assert!(prices["faced"].is_null(), "{d}");
        let cash = paid(wide, &steps, false);
        assert!(cash["decisions"][0]["prices"].is_null(), "{cash}");

        // four-three never bets into sets. The user is next after the second
        // player, not after the first
        for (who, kept) in [(1, true), (0, false)] {
            let mut ranges = ["KK,77", "KK,77", "KQs,AA"];
            ranges[who] = "4c3c";
            let before = (0..who).map(|p| step(p, "check", 0.0));
            let steps: Vec<_> = before.chain([step(who, "bet", 14.0)]).collect();
            let out = paid(ranges, &steps, true);
            let cut = &out["cut"];
            assert_eq!((&cut["who"], &cut["seat"]), (&"other".into(), &who.into()));
            assert_eq!(cut["prices"]["actions"][1].is_array(), kept, "{cut}");
            assert_eq!(cut["prices"]["faced"].is_array(), kept, "{cut}");
        }
    }

    /// Ranges for a turn with KhQh in the third one.
    const RANGES: [&str; 3] = [
        "77,AKs,KJs,KTs,QJs,JTs,T8s,KTo,88",
        "JJ,TT,QJs,KQo,AQs,QTs,T9s",
        "AA,77,22,AKs,KQs-KTs,JTs,87s,QTs,AJo",
    ];

    /// `of` with these fields set.
    fn with(mut of: serde_json::Value, fields: &serde_json::Value) -> serde_json::Value {
        for (name, value) in fields.as_object().unwrap() {
            of[name] = value.clone();
        }
        of
    }

    /// KhQh on a turn with 9 in the middle, and 26.5, 40 and 30 behind. A bet
    /// is half the pot there and 75% on the river. `facts`: what else the spot
    /// has.
    fn on_the_turn(
        hero: usize,
        ranges: [&str; 3],
        facts: &serde_json::Value,
        steps: serde_json::Value,
    ) -> Job3 {
        let mut job = hand(steps, hero, "KhQh");
        let spot = serde_json::json!({
            "board": "Ks7d2c5h", "ranges": ranges,
            "starting_pot": 9.0, "stacks": [26.5, 40.0, 30.0], "allin_threshold": 100.0,
        });
        job["three"]["spot"] = with(with(job["three"]["spot"].take(), &spot), facts);
        let row = |bet: &str, raise: &str| serde_json::json!({"bet": bet, "raise": raise});
        let streets = [row("50", ""), row("50", ""), row("75", "a")];
        let menu = serde_json::json!({"sizes": vec![streets; 3], "max_raises": 2});
        job["three"]["menus"] = serde_json::json!([menu, menu]);
        serde_json::from_value(job).unwrap()
    }

    /// A river that one of three has folded before is a river of two: their
    /// money is in the pot, and what they have left and the bounty on them are
    /// outside the hand. Its sizes are those of the same river set up for two
    /// players. (Nothing is solved on the turn here: the two bring the ranges
    /// they had, and nobody else can have the cards that were folded.)
    #[test]
    fn a_river_of_two_has_the_sizes_of_one_by_itself() {
        let rake = serde_json::json!({"rake_pct": 5.0, "rake_cap": 2.0});
        let prizes_3 = serde_json::json!({"icm": {
            "payouts": [50.0, 30.0, 20.0], "before_hand": [29.5, 43.0, 33.0], "others": [25.0],
            "bounties": {"seats": [1.0, 3.0, 1.5], "elsewhere": 4.0, "paid": 0.5},
        }});
        let prizes_2 = serde_json::json!({"icm": {
            "payouts": [50.0, 30.0, 20.0], "behind": [22.0, 25.5], "others": [25.0, 40.0],
            "bounties": {"seats": [1.0, 1.5], "elsewhere": 7.0, "paid": 0.5},
        }});
        let side_3 = serde_json::json!({"side_gains": [
            [6.0, -2.0, -3.0], [-1.0, 4.0, -2.0], [-3.0, -1.0, 5.0],
        ]});
        let side_2 = serde_json::json!({"side_gains": [[6.0, -2.0], [-1.0, 4.0]]});
        let act = |index: &usize| PathStep::Action { index: *index };
        // who folds and who the user is, the turn (0 a check or a fold, 1 a
        // bet or a call), and the chips and facts of the two spots
        for (gone, hero, turn, of_three, stack, of_two) in [
            (0, 2, &[0, 1, 1, 0][..], &rake, 25.5, &rake),
            (1, 2, &[0, 0, 1, 1, 0], &prizes_3, 22.0, &prizes_2),
            (2, 0, &[1, 1, 0], &side_3, 22.0, &side_2),
        ] {
            let mut ranges = ["AKs,KJs,QQ,JJ,A7s"; 3];
            (ranges[gone], ranges[hero]) = ("4d3d", "KK,77,KQs,QTs,JTs");
            let job = on_the_turn(hero, ranges, of_three, serde_json::json!([]));
            let config = job.three.menus[0].config(&job.three.spot).unwrap();
            let solver = MwSolver::new(Arc::new(MwSpot::new(config).unwrap()), Storage::F32);
            // first to act, or behind a check
            let river: &[usize] = if hero == 2 { &[0] } else { &[] };
            let card = PathStep::Card { card: "9s".into() };
            let path = turn.iter().map(act).chain([card]);
            let path: Vec<PathStep> = path.chain(river.iter().map(act)).collect();
            let (two, here, brings) = two_left(&solver, &path).unwrap();
            let me = (hero == two[1]) as usize;
            assert!(two[me] == hero && !two.contains(&gone), "{two:?}");
            let want = (46, 42); // KhQh
            let (bet, stop) = (Some(13.5), AtomicBool::new(false));
            let sizes = compare_from(here, brings, me, want, bet, &stop);

            let row = serde_json::json!({"bet": "75", "raise": "a", "donk": ""});
            let alone = serde_json::json!({
                "board": "Ks7d2c5h9s", "range_oop": ranges[two[0]], "range_ip": ranges[two[1]],
                "starting_pot": 18.0, "effective_stack": stack,
                "oop": vec![&row; 3], "ip": vec![&row; 3],
            });
            let alone: SpotRequest = serde_json::from_value(with(alone, of_two)).unwrap();
            let spot = Spot::new_with_limit(alone.to_spot_config().unwrap(), None).unwrap();
            let solver = Solver::with_storage(Arc::new(spot), Storage::F32);
            let view = solver.node_view(&river.iter().map(act).collect::<Vec<_>>());
            let alone = river_sizes::compare(&alone, &view.unwrap(), me, want, bet, &stop);

            let [sizes, alone] = [sizes, alone].map(|s| s.unwrap().unwrap());
            assert_eq!(sizes["rows"].as_array().unwrap().len(), 5, "{sizes}");
            assert_eq!(sizes, alone);
        }
    }

    /// SIZES says of a check and of the bet that was made what the solve of three
    /// says of them. The cards that were folded count: without them the check
    /// would be 0.3 to 0.7 off here.
    #[test]
    fn sizes_go_with_the_solve_of_three() {
        let steps = serde_json::json!([
            step(0, "check", 0.0),
            step(1, "check", 0.0),
            step(2, "bet", 4.5),
            step(0, "call", 4.5),
            step(1, "fold", 0.0),
            {"kind": "card", "card": "9s"},
            step(0, "check", 0.0),
            step(2, "bet", 13.5),
        ]);
        let chips = serde_json::json!({"rake_pct": 5.0, "rake_cap": 2.0, "side_gains": [
            [6.0, -2.0, -3.0], [-1.0, 4.0, -2.0], [-3.0, -1.0, 5.0],
        ]});
        let prizes = serde_json::json!({"icm": {
            "payouts": [50.0, 30.0, 20.0], "before_hand": [29.5, 43.0, 33.0], "others": [25.0],
            "bounties": {"seats": [1.0, 3.0, 1.5], "elsewhere": 4.0, "paid": 0.5},
        }});
        for facts in [chips, prizes] {
            let goal = Goal {
                rounds: 300,
                target: 0.2,
            };
            let out = checked_to(&on_the_turn(2, RANGES, &facts, steps.clone()), goal);
            let out = out.ok().expect("a hand that is checked");
            let [turn, river] = &out["decisions"].as_array().unwrap()[..] else {
                panic!("two decisions: {out}");
            };
            let null = &serde_json::Value::Null;
            assert_eq!((&turn["players"], &turn["sizes"]), (&3.into(), null));
            assert_eq!(
                (&river["players"], &river["aside"]),
                (&2.into(), &false.into())
            );
            let sizes = &river["sizes"];
            let own = sizes["you"].as_u64().unwrap() as usize - 1;
            let alone = [&sizes["check"], &sizes["rows"][own]["ev"]];
            for (i, most) in [(0, 0.1), (1, 0.5)] {
                let [of_three, alone] = [&river["evs"][i], alone[i]].map(|v| v.as_f64().unwrap());
                println!("{of_three:.3} bb in the solve of three, {alone:.3} in SIZES");
                assert!((of_three - alone).abs() < most, "{river}");
            }
        }
    }

    /// A river with all three in has no sizes, and one with room for the all-in
    /// only says so: the page tells it from a check that had no sizes yet.
    #[test]
    fn a_river_without_sizes_says_why() {
        let facts = serde_json::json!({"stacks": [9.0, 9.0, 9.0]});
        let check = |who| step(who, "check", 0.0);
        let river = |turn: &[serde_json::Value], river: &[serde_json::Value]| {
            let card = serde_json::json!({"kind": "card", "card": "9s"});
            let steps = [turn, &[card], river].concat();
            let out = done(&on_the_turn(2, RANGES, &facts, steps.into()));
            let last = out["decisions"].as_array().unwrap().last().unwrap().clone();
            assert_eq!(last["street"], 2, "{out}");
            (last["players"].clone(), last["sizes"].clone())
        };
        let all_check = [0, 1, 2].map(check);
        let (players, sizes) = river(&all_check, &all_check);
        assert_eq!((players, sizes), (3.into(), serde_json::Value::Null));

        let (bet, call) = (step(2, "bet", 4.5), step(0, "call", 4.5));
        let one_folds = [check(0), check(1), bet.clone(), call, step(1, "fold", 0.0)];
        let (players, sizes) = river(&one_folds, &[check(0), bet]);
        assert_eq!(
            (players, &sizes["none"]),
            (2.into(), &"one".into()),
            "{sizes}"
        );
    }

    #[test]
    fn the_widest_menu_that_fits_is_taken() {
        let job = job(serde_json::json!([]), 0, "KhQh");
        let sizes: Vec<MwSize> = job
            .three
            .menus
            .iter()
            .map(|m| MwSpot::measure(&m.config(&job.three.spot).unwrap(), None).unwrap())
            .collect();
        assert!(sizes[0].swept > sizes[1].swept);
        let menu = |ram: f64, card: Option<f64>| choose(&job.three, ram, card, 4).map(|c| c.menu);
        assert_eq!(menu(4000.0, None), Ok(0));
        assert_eq!(menu(4000.0, Some(20_000.0)), Ok(0));
        // a card with room for the second one, and one with room for neither:
        // it may still take that one in parts
        let room = |k: usize| sizes[k].swept as f64 * 4.7 / 1e6;
        assert_eq!(menu(4000.0, Some(room(1))), Ok(1));
        assert_eq!(menu(4000.0, Some(room(1) / 3.0)), Ok(1));
        // the computer's own memory
        assert_eq!(menu(host_mb(&sizes[1], 4.0) + 0.1, None), Ok(1));
        let short = menu(host_mb(&sizes[1], 4.0) - 0.1, None).unwrap_err();
        assert!(short.contains("GB of memory"));
        let amounts: Vec<f64> = short
            .split_whitespace()
            .filter_map(|word| word.parse().ok())
            .collect();
        assert_eq!(amounts.len(), 2);
        assert!(amounts[0] > amounts[1], "{short}");
        assert!(job.cost(4000.0, None) > 0.0);
        assert_eq!(job.cost(0.0, None), 0.0);

        // 400 bb deep with nearly every hand: too much for four threads
        let mut deep = job.clone();
        deep.three.spot = serde_json::from_value(serde_json::json!({
            "board": "Ks7d2c", "ranges": ["22+,A2+,K2+,Q2+", "22+,A2+,K2+,Q2+", "22+,A2+,K2+,Q2+"],
            "starting_pot": 6.0, "stacks": [400.0, 400.0, 400.0], "sizes": [],
        }))
        .unwrap();
        let why = choose(&deep.three, 48_000.0, None, 4).err().unwrap();
        assert!(why.contains("graphics card"), "{why}");
    }

    /// With the menus of web/js/hand_three.js: a 3-bet pot, and a normal raise
    /// that both blinds call 100 bb deep.
    #[test]
    fn a_processor_with_more_threads_takes_more() {
        let menu = |bet: [&str; 3], raise: [&str; 3], raises: u8| {
            let rows = [0, 1, 2].map(|st| serde_json::json!({"bet": bet[st], "raise": raise[st]}));
            serde_json::json!({"sizes": vec![rows; 3], "max_raises": raises})
        };
        let menus = [
            menu(["33 75", "75", "33 75"], ["60"; 3], 2),
            menu(["33 75", "75", "75"], ["60"; 3], 2),
            menu(["50", "75", "75"], ["60"; 3], 2),
            menu(["50", "75", "75"], ["100"; 3], 2),
            menu(["50", "75", "75"], ["100"; 3], 1),
            menu(["50", "75", "75"], ["150"; 3], 1),
            menu(["50", "75", "75"], ["100", "", ""], 1),
        ];
        let taken = |board: &str, ranges: [&str; 3], pot: f64, behind: f64, threads: usize| {
            let three = serde_json::json!({"menus": menus, "spot": {
                "board": board, "ranges": ranges, "sizes": [],
                "starting_pot": pot, "stacks": vec![behind; 3],
            }});
            let three: Three = serde_json::from_value(three).unwrap();
            choose(&three, 48_000.0, None, threads).map(|c| c.menu).ok()
        };
        let raised = [
            "TT-QQ,AQs+,AKo,KQs,AJs",
            "99-QQ,AQs+,AKo,KQs,QJs,JTs",
            "QQ+,AKs,AKo,A5s,A4s,KQs,AQo",
        ];
        let threebet = |threads| taken("Ts6d2c", raised, 30.0, 90.0, threads);
        assert_eq!(
            [1, 4, 8, 16].map(threebet),
            [Some(6), Some(2), Some(1), Some(0)]
        );
        let wide = [
            "22-JJ,A2s-AQs,KTs+,QTs+,JTs,T9s,98s,87s,76s,65s,AJo,AQo,KQo",
            "22-99,A2s-ATs,K2s+,Q5s+,J7s+,T7s+,96s+,86s+,75s+,64s+,54s,A5o-AJo,K9o+,Q9o+,J9o+,T9o,98o",
            "22+,A2s+,K2s+,Q4s+,J6s+,T6s+,96s+,85s+,75s+,64s+,53s+,A2o+,K8o+,Q9o+,J9o+,T9o",
        ];
        let single = |threads| taken("Ks7s2c", wide, 7.5, 97.5, threads);
        assert_eq!([2, 4, 8].map(single), [None, None, Some(6)]);
    }

    #[test]
    fn a_job_of_three_is_read_beside_those_of_two() {
        let good = hand(serde_json::json!([step(2, "check", 0.0)]), 2, "AhKd");
        let read = |v: &serde_json::Value| serde_json::from_value::<Job>(v.clone());
        assert!(matches!(read(&good), Ok(Job::Three(_))));
        assert!(read(&good).unwrap().check().is_ok());
        let bad = |change: &dyn Fn(&mut serde_json::Value)| {
            let mut v = good.clone();
            change(&mut v);
            read(&v).unwrap().check().unwrap_err()
        };
        assert!(bad(&|v| v["hero"] = 3.into()).contains("hero"));
        assert!(bad(&|v| v["combo"] = "KsAd".into()).contains("overlap"));
        assert!(bad(&|v| v["steps"][0]["who"] = 3.into()).contains("0 to 2"));
        assert!(bad(&|v| v["three"]["menus"] = serde_json::json!([])).contains("menus"));
        assert!(bad(&|v| v["three"]["spot"]["board"] = "Ks7d".into()).contains("three board"));
        assert!(bad(&|v| v["three"]["menus"][0]["sizes"][1][0]["bet"] = "x".into()).len() > 10);
        // what is wrong with one that cannot be read is said
        let mut v = good.clone();
        v["three"]["spot"]["stack"] = 4.into();
        let why = read(&v).err().unwrap().to_string();
        assert!(why.contains("unknown field `stack`"), "{why}");
        assert!(read(&serde_json::json!({"id": "x"})).is_err());
    }
}
