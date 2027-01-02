//! Two players after the flop on the graphics card and on the CPU, over random
//! games: from the same strategies one round must do the same sums on both, and
//! both must measure the same accuracy.
//!
//!     SOLVER_RANDOM=300 cargo test --release -p solver --features rocm --test random_postflop -- --ignored --nocapture
//!
//! `gpu` for NVIDIA, `metal` for a Mac. A game that goes wrong is printed with
//! its number; SOLVER_RANDOM_FROM=number SOLVER_RANDOM=1 plays it alone.
#![cfg(any(feature = "card", all(feature = "metal", target_os = "macos")))]

mod after_flop;
mod dice;

use std::sync::Arc;

use after_flop::{
    board, dealt, prizes, range, same_round, side_gains, well_kept, Decision, Kept, Learned,
};
use dice::{far, play_all, setting, Dice};
#[cfg(feature = "card")]
use solver::gpu::{plan::RiverMode, GpuSolver, HuGpuOptions};
#[cfg(not(feature = "card"))]
use solver::metal::MetalSolver;
use solver::{
    query::{HandEdit, PostflopStats},
    seven_deuce::SevenDeucePrize,
    tree::{parse_sizes, StreetSizing, TreeConfig, KIND_CHANCE},
    warm::WARM_CLOCK,
    Algorithm, LockMode, PathStep, Solver, Spot, SpotConfig, Storage,
};

#[cfg(feature = "card")]
struct Card(GpuSolver);

#[cfg(feature = "card")]
impl Card {
    /// In one of the ways it has for more and for less memory.
    fn new(s: &Solver, d: &mut Dice) -> Result<(Card, Kept), String> {
        let small = s.storage == Storage::Compressed;
        let mut kept = Kept::exactly("whole");
        let mut groups = String::new();
        let mut options = HuGpuOptions::default();
        match d.below(6) {
            0 | 1 => return Ok((Card(GpuSolver::new(s)?), kept)),
            2 => {
                kept.plan = "without the ends of the hands".into();
                options.terminal_scratch = Some(true);
            }
            3 => {
                kept.plan = "packed".into();
                options.full_arenas = Some(false);
            }
            4 => {
                let cards = 1 + d.below(12);
                kept.plan = format!("{cards} cards at a time");
                options.max_cards_per_group = Some(cards);
            }
            _ if small => {
                options.small = Some(d.pick(&RiverMode::ALL));
                if d.chance(0.5) {
                    let cards = 1 + d.below(12);
                    groups = format!(", {cards} cards at a time");
                    options.max_cards_per_group = Some(cards);
                }
            }
            _ => {}
        }
        match GpuSolver::with_options(s, &options) {
            Ok(gpu) => {
                // What it has, not what it was asked for: a spot that starts on
                // the river has that in 16 bits always.
                if let Some(river) = gpu.small_numbers() {
                    kept = Kept::small(river);
                    kept.plan += &groups;
                }
                Ok((Card(gpu), kept))
            }
            // (locks, fits and the trust dial have no groups and no small numbers)
            Err(_) => Ok((Card(GpuSolver::new(s)?), Kept::exactly("whole"))),
        }
    }

    fn round(&mut self) -> Result<(), String> {
        self.0.iterate()
    }

    fn measure(&mut self, s: &Solver) -> Result<Vec<f64>, String> {
        if s.rnr_active().is_none() {
            return Ok(vec![self.0.exploitability(s)?]);
        }
        let read = self.0.trust_readout(s)?;
        Ok(vec![
            read.exploitability,
            read.hero_ev_vs_read,
            read.hero_ev_vs_mixture,
            read.villain_best_response_ev,
        ])
    }

    fn fetch(&mut self, s: &mut Solver) -> Result<(), String> {
        self.0.sync_to_cpu(s)?;
        self.0.download_fits(s)
    }
}

#[cfg(not(feature = "card"))]
struct Card(MetalSolver);

#[cfg(not(feature = "card"))]
impl Card {
    fn new(s: &Solver, _: &mut Dice) -> Result<(Card, Kept), String> {
        Ok((Card(MetalSolver::new(s)?), Kept::exactly("Metal")))
    }

    fn round(&mut self) -> Result<(), String> {
        self.0.iterate()
    }

    fn measure(&mut self, s: &Solver) -> Result<Vec<f64>, String> {
        Ok(vec![self.0.exploitability(s)?])
    }

    fn fetch(&mut self, s: &mut Solver) -> Result<(), String> {
        self.0.sync_to_cpu(s)
    }
}

/// The CPU's measure of the same.
fn measured(s: &Solver) -> Result<Vec<f64>, String> {
    if s.rnr_active().is_none() {
        return Ok(vec![s.exploitability()]);
    }
    let read = s.trust_readout()?;
    Ok(vec![
        read.exploitability,
        read.hero_ev_vs_read,
        read.hero_ev_vs_mixture,
        read.villain_best_response_ev,
    ])
}

/// What each player has learned, in the order they do. With the trust dial a
/// player with a model is two: the one who plays by it, and the free one.
fn learned(s: &Solver) -> Vec<Learned<'_>> {
    let tree = &s.spot.tree;
    let nodes = tree.nodes.iter();
    let ways = nodes.map(|n| (n.kind == KIND_CHANCE, n.children_start, n.num_children));
    let dealt = dealt(ways, &tree.children);
    let of = |p: usize, regrets, sums| {
        let own = tree.nodes.iter().zip(&dealt).enumerate();
        // (a decision with one action has no numbers)
        let own = own.filter(|(_, (n, _))| n.has_data() && n.player as usize == p);
        Learned {
            hands: s.spot.hands[p].iter().map(|h| h.mask).collect(),
            decisions: own
                .map(|(node, (n, dealt))| Decision {
                    node: node as u32,
                    at: n.data_offset,
                    actions: n.num_children as usize,
                    dealt: *dealt,
                    river: n.street == 2,
                })
                .collect(),
            regrets,
            sums,
        }
    };
    let mut out = Vec::new();
    for p in 0..2 {
        out.push(of(p, &s.regrets[p], &s.strat[p]));
        if let Some((_, regrets, sums)) = s.free_villain().filter(|free| free.0 == p) {
            out.push(of(p, regrets, sums));
        }
    }
    out
}

/// The prize for 7-2 in game `number`, if it has one, and what the two ranges
/// hold for it on top of their own hands: hardly any range has 7-2.
fn seven_deuce(number: u64) -> Option<(SevenDeucePrize, [String; 2])> {
    // (thrown apart from the rest, as the side games are)
    let mut d = Dice::new(!number ^ 0x0702);
    if !d.chance(0.25) && setting("SOLVER_RANDOM_PRIZES") != Some(1) {
        return None;
    }
    let pay = d.pick(&[0.5, 2.0, 5.0, 30.0]);
    let others = d.pick(&[0, 0, 1, 5]) as f64;
    let prize = SevenDeucePrize {
        gain: pay * (1.0 + others),
        pay: if d.chance(0.1) { 0.0 } else { pay },
        suited: d.chance(0.6),
    };
    let more = d.pick(&[
        [",72", ",72"],
        [",72o:0.5", ",72s:0.25"],
        [",72", ""],
        ["", ",72o"],
        [",7c2c,7h2c:0.75", ",72:0.3"],
    ]);
    Some((prize, more.map(String::from)))
}

fn spot(number: u64, d: &mut Dice) -> Result<Spot, String> {
    let cards = d.pick(&[3, 3, 4, 4, 5]);
    let pot = d.pick(&[2.0, 6.0, 10.0, 60.0]);
    let stack = pot * d.pick(&[0.3, 1.0, 2.5, 8.0, 20.0]);
    let (bets, raises): (&[&str], &[&str]) = match cards {
        3 => (&["", "50", "33", "100", "a", "e"], &["", "", "60", "3x"]),
        _ => (
            &[
                "",
                "50",
                "33, 75",
                "100, a",
                "a",
                "25, 75, 150",
                "2e",
                "a200",
            ],
            &["", "60", "2.5x", "50, a", "100"],
        ),
    };
    let street = |d: &mut Dice, donks: bool| StreetSizing {
        bet: parse_sizes(d.pick(bets)).unwrap(),
        raise: parse_sizes(d.pick(raises)).unwrap(),
        donk: parse_sizes(d.pick(if donks { &["", "33", "75"][..] } else { &[""] })).unwrap(),
    };
    let mut tree = TreeConfig {
        starting_pot: pot,
        effective_stack: stack,
        oop: std::array::from_fn(|_| street(d, true)),
        ip: std::array::from_fn(|_| street(d, false)),
        allin_threshold: d.pick(&[0.4, 0.67, 0.85, 1.0]),
        add_allin: d.chance(0.3),
        max_raises: 1 + d.below(if cards == 3 { 2 } else { 4 }) as u8,
        single_action_rows: None,
        carry_aggressor_through_checks: d.chance(0.1).then_some(true),
        ..Default::default()
    };
    if d.chance(0.25) {
        let deeper = d
            .chance(0.6)
            .then(|| vec![stack, stack * (1.0 + d.share())]);
        tree.icm = Some(prizes(d, 2, deeper));
    } else if d.chance(0.5) {
        tree.rake_pct = d.pick(&[0.025, 0.05, 0.1]);
        tree.rake_cap = d.pick(&[0.0, 0.5, 3.0]);
    }
    if tree.icm.is_none() {
        tree.side_gains = side_gains(number, 2);
    }
    let most = [12, 40, 169][cards - 3];
    let mut config = SpotConfig {
        board: board(d, cards),
        range_oop: range(d, most),
        range_ip: range(d, most),
        tree,
    };
    // (a Mac's GPU leaves the prize for 7-2 to the CPU)
    let seven_deuce = seven_deuce(number).filter(|_| cfg!(feature = "card"));
    if let (None, Some((prize, more))) = (&config.tree.icm, seven_deuce) {
        config.tree.seven_deuce = Some(prize);
        config.range_oop += &more[0];
        config.range_ip += &more[1];
    }
    Spot::new_with_limit(config, Some(400_000))
}

/// Where some line of the game ends up: a decision, and the way to it.
fn decision(s: &Solver, d: &mut Dice) -> (Vec<PathStep>, usize, usize) {
    let mut path = Vec::new();
    let mut last = (Vec::new(), 0, 0);
    let mut deal = 0;
    for _ in 0..12 {
        let view = s.node_view(&path).unwrap();
        if let Some(cards) = view.available_cards.filter(|cards| !cards.is_empty()) {
            deal += 1;
            path.push(PathStep::Card {
                card: d.pick(&cards),
            });
            continue;
        }
        let Some(player) = view.player.filter(|_| !view.actions.is_empty()) else {
            break;
        };
        last = (path.clone(), player as usize, view.actions.len());
        if d.chance(0.35 / (1 + deal) as f64) {
            break;
        }
        path.push(PathStep::Action {
            index: d.below(view.actions.len()),
        });
    }
    last
}

/// What a user may do with a solve: go on, lock spots, give a player a model
/// or trust it in part, solve on from one spot. Whatever the app refuses is
/// left out.
fn at_the_table(mut s: Solver, d: &mut Dice) -> (Solver, Vec<String>) {
    let mut done = Vec::new();
    let rounds = |s: &mut Solver, n: usize| (0..n).for_each(|_| s.iterate());
    // (a solve that has more rounds behind it goes on from fewer after a lock)
    let little = s.spot.tree.data_size.iter().sum::<u64>() < 1_000_000;
    let long = little && d.chance(0.2);
    rounds(
        &mut s,
        d.below(6) + if long { WARM_CLOCK as usize } else { 0 },
    );
    if s.iteration > 0 && d.chance(0.5) {
        for _ in 0..1 + d.below(3) {
            let (path, player, na) = decision(&s, d);
            let freqs: Vec<f32> = (0..na).map(|_| d.share() as f32 + 1e-3).collect();
            let (what, mode) = match d.below(4) {
                0 => ("as played", LockMode::Freeze),
                1 => ("shifted", LockMode::Range { freqs }),
                2 => ("fitted", LockMode::Fit { freqs }),
                _ => {
                    let hands = &s.spot.hands[player];
                    let hand = &hands[d.below(hands.len())];
                    let combo = [hand.c1, hand.c2]
                        .map(solver::cards::card_to_string)
                        .concat();
                    let edits = vec![HandEdit { combo, freqs }];
                    ("a hand", LockMode::Hands { edits })
                }
            };
            if s.lock_node(&path, mode, "random".into()).is_ok() {
                done.push(format!("lock ({what}) after {} steps", path.len()));
            }
        }
    }
    // (a Mac's GPU leaves these two to the CPU)
    let card = cfg!(feature = "card");
    if s.iteration > 0 && d.chance(0.15) {
        let villain = d.below(2);
        let share = |d: &mut Dice| [0; 3].map(|_| (100.0 * d.share()).round() as f32);
        let stats = PostflopStats {
            contextual_betting: None,
            cbet: share(d),
            fold_to_bet: share(d),
            fold_to_pot: None,
            raise_bet: 10.0,
            donk: 20.0,
            bet_size: d.pick(&["min", "max"]).into(),
            lead: None,
            stab: None,
            bet_pct: None,
        };
        s.ensure_symmetric();
        if s.lock_profile(villain, &stats, None).is_ok() {
            done.push(format!("a model for player {villain}"));
            let trust = d.pick(&[None, Some(0.4), Some(0.9)]).filter(|_| card);
            if trust.is_some() && s.set_trust(trust).is_ok() {
                done.push(format!("trust {trust:?}"));
            }
        }
    }
    if s.iteration > 0 && card && d.chance(0.15) {
        let (path, _, na) = decision(&s, d);
        let freqs: Vec<f32> = (0..na).map(|_| d.share() as f32 + 1e-3).collect();
        if s.add_fit(&path, &freqs, "random".into()).is_ok() {
            done.push(format!("a fit after {} steps", path.len()));
        }
    }
    if s.iteration > 0 && d.chance(0.2) {
        s.ensure_symmetric();
        let (path, ..) = decision(&s, d);
        let sizes = parse_sizes(d.pick(&["", "", "40", "80, a"])).unwrap();
        let sizes = Some(&sizes[..]).filter(|sizes| !sizes.is_empty());
        let branch = s.branch_at(&path).map(Arc::new);
        let branch = branch.and_then(|b| Ok((b.spot(sizes, Some(400_000))?, b)));
        if let Ok((spot, branch)) = branch {
            let (algo, alike) = (s.algo, s.use_isomorphism);
            s = branch.solver(spot, s.storage).solver;
            (s.algo, s.use_isomorphism) = (algo, alike);
            done.push(format!("on from after {} steps", path.len()));
            rounds(&mut s, d.below(4));
        }
    }
    if d.chance(0.5) {
        s.restart_after_locks(s.iteration);
    }
    let least = s.rnr_active().is_some() as usize;
    rounds(&mut s, d.below(4) + least);
    if d.chance(0.3) {
        s.ensure_symmetric(); // as Browse does
    }
    done.push(format!("round {}", s.iteration));
    (s, done)
}

fn play(number: u64) -> Result<String, String> {
    let mut d = Dice::new(number);
    // one that the CPU does a round of in a moment
    let spot = loop {
        let Ok(spot) = spot(number, &mut d) else {
            continue;
        };
        let numbers: u64 = spot.tree.data_size.iter().sum();
        if (1..=20_000_000).contains(&numbers) && spot.hands.iter().all(|h| !h.is_empty()) {
            break Arc::new(spot);
        }
    };
    let storage = d.pick(&[Storage::F32, Storage::F32, Storage::Compressed]);
    // (the third there is runs on the CPU only)
    let algo = d.pick(&[Algorithm::Dcfr, Algorithm::Dcfr, Algorithm::CfrPlus]);
    let alike = d.chance(0.6);
    let table = d.clone();
    let build = || {
        let mut s = Solver::with_storage(spot.clone(), storage);
        s.algo = algo;
        s.use_isomorphism = alike;
        let (mut s, done) = at_the_table(s, &mut table.clone());
        s.prepare_fits();
        (s, done.join(", "))
    };
    let (mut cpu, done) = build();
    let (mut host, _) = build();
    let config = serde_json::to_string(&spot.config).unwrap();
    let named = |what: String| {
        format!("{what}\n  {config}\n  {storage:?}, {algo:?}, suits folded: {alike}; {done}")
    };
    let (mut card, kept) = Card::new(&host, &mut d).map_err(named)?;
    let named = |what: String| named(format!("{what} ({})", kept.plan));
    let pot = spot.tree.config.starting_pot;
    let mut most = 0f64;
    let mut same_measure = |card: &mut Card, s: &Solver, when: &str| {
        let (x, y) = (measured(s)?, card.measure(s)?);
        let apart = far(&x, &y) / pot * 100.0;
        most = most.max(apart);
        // (the CPU's copy of a card's numbers may be in 16 bits)
        let limit = match storage {
            Storage::F32 => 0.005,
            Storage::Compressed => 0.02,
        };
        match apart < limit {
            true => Ok(()),
            false => Err(format!("{when}: {x:?} chips on the CPU, {y:?} on the card")),
        }
    };
    if kept.step > 0.0 {
        // What is too little for its steps is gone, and such a hand plays
        // another way. So the CPU starts from what the card has.
        card.fetch(&mut cpu).map_err(named)?;
        cpu.ensure_symmetric();
        host.ensure_symmetric();
        well_kept(&learned(&host), &learned(&cpu), kept.step).map_err(named)?;
        if kept.squares[0].is_some() {
            let of = learned(&cpu);
            let full: Vec<_> = of.iter().map(|of| of.in_full(kept.squares)).collect();
            drop(of);
            let mut full = full.into_iter();
            for p in 0..2 {
                [cpu.regrets[p], cpu.strat[p]] = full.next().unwrap();
                if let Some((_, regrets, sums)) = cpu.free_villain_mut().filter(|free| free.0 == p)
                {
                    [*regrets, *sums] = full.next().unwrap();
                }
            }
            cpu.storage = Storage::F32;
        }
    }
    same_measure(&mut card, &cpu, "at the start").map_err(named)?;
    let small = storage == Storage::Compressed;
    let plain: Vec<bool> = learned(&cpu)
        .iter()
        .map(|of| !small || of.plain())
        .collect();
    cpu.iterate();
    card.round().map_err(named)?;
    card.fetch(&mut host).map_err(named)?;
    if cpu.iteration != host.iteration {
        let rounds = format!("round {} and {}", cpu.iteration, host.iteration);
        return Err(named(rounds));
    }
    // (then every branch has numbers, those alike by suit the same)
    cpu.ensure_symmetric();
    host.ensure_symmetric();
    let step = if small { 1e-4 + kept.step } else { 0.0 };
    let told = same_round(&learned(&cpu), &learned(&host), &plain, !small, step).map_err(named)?;
    for _ in 0..3 {
        card.round().map_err(named)?;
    }
    card.fetch(&mut host).map_err(named)?;
    same_measure(&mut card, &host, "after four rounds").map_err(named)?;
    let side_game = match spot.config.tree.side_gains {
        Some(_) => "a side game, ",
        None => "",
    };
    let prize = match &spot.prize {
        Some(prize) if prize.in_play() => "a prize for 7-2, ",
        _ => "",
    };
    Ok(format!(
        "{side_game}{prize}{} cards, {} x {} hands, {} spots, {storage:?} {algo:?}, {}: {told}, measured \
         {most:.1e}% apart; {done}",
        host.spot.board.len(),
        host.spot.hands[0].len(),
        host.spot.hands[1].len(),
        host.spot.tree.nodes.len(),
        kept.plan,
    ))
}

#[test]
#[ignore = "takes minutes; see the top of this file"]
fn random_postflop_games_match_the_cpu() {
    play_all(play);
}
