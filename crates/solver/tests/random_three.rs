//! Three players after the flop on the graphics card and on the CPU, over
//! random games: from the same strategies one round must do the same sums on
//! both, and both must measure the same accuracy.
//!
//!     cargo test --release -p solver --features rocm --test random_three -- --ignored --nocapture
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
use dice::{far, play_all, Dice};
#[cfg(not(feature = "card"))]
use solver::metal::three::MwMetalSolver;
#[cfg(feature = "card")]
use solver::{
    gpu::plan::RiverMode,
    multiway::gpu::{MwGpuOptions, MwGpuSolver, SmallNumbers},
};
use solver::{
    multiway::{query::node_view, MwProgress, MwSolver, MwSpot, MwSpotConfig, MwTreeConfig, NP},
    query::HandEdit,
    tree::{parse_sizes, StreetSizing, KIND_ACTION, KIND_CHANCE},
    warm::WARM_CLOCK,
    Algorithm, LockMode, PathStep, Storage,
};

#[cfg(feature = "card")]
struct Card(MwGpuSolver);

#[cfg(feature = "card")]
impl Card {
    /// In one of the ways it has for more and for less memory.
    fn new(s: &mut MwSolver, d: &mut Dice) -> Result<(Card, Kept), String> {
        let mut options = MwGpuOptions::default();
        let mut kept = Kept::exactly("whole");
        match d.below(6) {
            0 | 1 => {}
            // (those alike by suit have no predictions to go on from)
            2 if s.algo != Algorithm::PcfrPlus => {
                kept.plan = "every branch".into();
                options.no_isomorphism = true;
                s.ensure_symmetric(); // those alike by suit need numbers too
            }
            2 | 3 => {
                kept.plan = "in 16 bits".into();
                kept.step = 1.0 / 32767.0;
                options.storage = Some(Storage::Compressed);
            }
            _ => {
                let river = d.pick(&RiverMode::ALL);
                kept = Kept::small(river);
                options.small = SmallNumbers::Always(river);
            }
        }
        if d.chance(0.4) {
            let cards = 1 + d.below(12);
            kept.plan += &format!(", {cards} cards at a time");
            options.max_cards_per_group = Some(cards);
        }
        match MwGpuSolver::from_solver_with(s, &options) {
            Ok(gpu) => Ok((Card(gpu), kept)),
            // (some games have no small numbers)
            Err(_) => Ok((Card(MwGpuSolver::from_solver(s)?), Kept::exactly("whole"))),
        }
    }

    fn round(&mut self) -> Result<(), String> {
        self.0.iterate()
    }

    fn measure(&mut self) -> Result<MwProgress, String> {
        self.0.progress(0.0)
    }

    fn fetch(&mut self, s: &mut MwSolver) -> Result<(), String> {
        *s = self.0.to_cpu()?;
        Ok(())
    }
}

#[cfg(not(feature = "card"))]
struct Card(MwMetalSolver);

#[cfg(not(feature = "card"))]
impl Card {
    fn new(s: &mut MwSolver, _: &mut Dice) -> Result<(Card, Kept), String> {
        Ok((Card(MwMetalSolver::new(s)?), Kept::exactly("Metal")))
    }

    fn round(&mut self) -> Result<(), String> {
        self.0.iterate()
    }

    fn measure(&mut self) -> Result<MwProgress, String> {
        self.0.progress(0.0)
    }

    fn fetch(&mut self, s: &mut MwSolver) -> Result<(), String> {
        self.0.sync_to_cpu(s)
    }
}

/// What each player has learned.
fn learned(s: &MwSolver) -> [Learned<'_>; NP] {
    let tree = &s.spot.tree;
    let nodes = tree.nodes.iter();
    let ways = nodes.map(|n| (n.kind == KIND_CHANCE, n.children_start, n.num_children));
    let dealt = dealt(ways, &tree.children);
    std::array::from_fn(|p| {
        let own = tree.nodes.iter().zip(&dealt).enumerate();
        let own = own.filter(|(_, (n, _))| n.kind == KIND_ACTION && n.player as usize == p);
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
            regrets: &s.regrets[p],
            sums: &s.strat[p],
        }
    })
}

fn spot(number: u64, d: &mut Dice) -> Result<MwSpot, String> {
    let cards = d.pick(&[3, 4, 4, 5, 5]);
    let pot = d.pick(&[3.0, 9.0, 30.0]);
    let depth = |d: &mut Dice| pot * d.pick(&[0.2, 0.5, 1.0, 1.7, 3.0, 8.0]);
    let mut stacks = [depth(d); NP];
    if d.chance(0.6) {
        stacks = stacks.map(|_| depth(d));
    }
    // (a flop is dealt some two thousand rivers)
    let (bets, raises): (&[&str], &[&str]) = match cards {
        3 => (&["", "", "", "50", "a"], &["", "", "", "a"]),
        4 => (&["", "50", "100", "a", "e", "33, a"], &["", "", "60", "3x"]),
        _ => (
            &["", "50", "33, 75", "a", "25, 75, 150", "2e", "a200"],
            &["", "60", "2.5x", "50, a"],
        ),
    };
    let street = |d: &mut Dice| StreetSizing {
        bet: parse_sizes(d.pick(bets)).unwrap(),
        raise: parse_sizes(d.pick(raises)).unwrap(),
        donk: vec![],
    };
    let mut tree = MwTreeConfig {
        starting_pot: pot,
        stacks,
        rake_pct: 0.0,
        rake_cap: 0.0,
        sizing: std::array::from_fn(|_| std::array::from_fn(|_| street(d))),
        allin_threshold: d.pick(&[0.4, 0.67, 0.85, 1.0]),
        add_allin: d.chance(0.2),
        max_raises: 1 + d.below(3) as u8,
        icm: None,
        side_gains: None,
        old_unequal_stacks: None,
        old_chip_limit: None,
    };
    if d.chance(0.3) {
        tree.icm = Some(prizes(d, NP, None));
    } else if d.chance(0.5) {
        tree.rake_pct = d.pick(&[0.025, 0.05, 0.1]);
        tree.rake_cap = d.pick(&[0.0, 0.5, 3.0]);
    }
    if tree.icm.is_none() {
        tree.side_gains = side_gains(number, NP);
    }
    let most = [6, 20, 100][cards - 3];
    let config = MwSpotConfig {
        board: board(d, cards),
        ranges: std::array::from_fn(|_| range(d, most)),
        tree,
        seats: None,
    };
    MwSpot::new_with_limit(config, Some(300_000))
}

/// Where some line of the game ends up: a decision, and the way to it.
fn decision(s: &MwSolver, d: &mut Dice) -> (Vec<PathStep>, usize, usize) {
    let mut path = Vec::new();
    let mut last = (Vec::new(), 0, 0);
    for _ in 0..14 {
        let view = node_view(s, &path).unwrap();
        if let Some(cards) = view.available_cards.filter(|cards| !cards.is_empty()) {
            let card = d.pick(&cards);
            path.push(PathStep::Card { card });
            continue;
        }
        let Some(player) = view.player.filter(|_| !view.actions.is_empty()) else {
            break;
        };
        last = (path.clone(), player as usize, view.actions.len());
        if d.chance(0.25) {
            break;
        }
        let index = d.below(view.actions.len());
        path.push(PathStep::Action { index });
    }
    last
}

/// What a user may do with a solve: go on, lock spots, solve on from one of
/// them. Whatever the app refuses is left out.
fn at_the_table(mut s: MwSolver, d: &mut Dice) -> (MwSolver, Vec<String>) {
    let mut done = Vec::new();
    let rounds = |s: &mut MwSolver, n: usize| (0..n).for_each(|_| s.iterate());
    // (a solve that has more rounds behind it goes on from fewer after a lock)
    let little = s.spot.tree.data_size.iter().sum::<u64>() < 300_000;
    let long = little && d.chance(0.2);
    rounds(
        &mut s,
        d.below(6) + if long { WARM_CLOCK as usize } else { 0 },
    );
    if s.iteration > 0 && d.chance(0.5) {
        for _ in 0..1 + d.below(3) {
            let (path, player, actions) = decision(&s, d);
            let freqs: Vec<f32> = (0..actions).map(|_| d.share() as f32 + 1e-3).collect();
            let (what, mode) = match d.below(4) {
                0 => ("as played", LockMode::Freeze),
                1 => ("shifted", LockMode::Range { freqs }),
                2 => ("fitted", LockMode::Fit { freqs }),
                _ => {
                    let hand = &s.spot.hands[player][d.below(s.spot.hands[player].len())];
                    let cards = [hand.c1, hand.c2].map(solver::cards::card_to_string);
                    let combo = cards.concat();
                    let edits = vec![HandEdit { combo, freqs }];
                    ("a hand", LockMode::Hands { edits })
                }
            };
            if s.lock_node(&path, mode, "random".into()).is_ok() {
                done.push(format!("lock ({what}) after {} steps", path.len()));
            }
        }
    }
    if s.iteration > 0 && d.chance(0.2) {
        s.ensure_symmetric();
        let (path, ..) = decision(&s, d);
        let sizes = d.pick(&["", "", "40", "80, a"]);
        let sizes = parse_sizes(sizes).unwrap();
        let sizes = Some(&sizes[..]).filter(|sizes| !sizes.is_empty());
        let branch = s.branch_at(&path).map(Arc::new);
        let branch = branch.and_then(|b| Ok((b.spot(sizes, Some(300_000))?, b)));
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
    rounds(&mut s, d.below(4));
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
        if (1..=8_000_000).contains(&numbers) && spot.hands.iter().all(|h| !h.is_empty()) {
            break Arc::new(spot);
        }
    };
    let storage = d.pick(&[Storage::F32, Storage::F32, Storage::Compressed]);
    let mut algo = d.pick(&[Algorithm::Dcfr, Algorithm::Dcfr, Algorithm::CfrPlus]);
    // (a Mac's GPU leaves this one to the CPU)
    if cfg!(feature = "card") && d.chance(0.15) {
        algo = Algorithm::PcfrPlus;
    }
    let alike = d.chance(0.6);
    let table = d.clone();
    let build = || {
        let mut s = MwSolver::new(spot.clone(), storage);
        s.algo = algo;
        s.use_isomorphism = alike;
        at_the_table(s, &mut table.clone())
    };
    let (mut cpu, done) = build();
    let (mut host, _) = build();
    let config = serde_json::to_string(&spot.config).unwrap();
    let done = done.join(", ");
    let named = |what: String| {
        format!("{what}\n  {config}\n  {storage:?}, {algo:?}, suits folded: {alike}; {done}")
    };
    let (mut card, kept) = Card::new(&mut host, &mut d).map_err(named)?;
    let named = |what: String| named(format!("{what} ({})", kept.plan));
    let pot = spot.tree.config.starting_pot;
    let mut most = 0f64;
    let mut same_measure = |card: &mut Card, s: &MwSolver, when: &str| {
        let read = |p: MwProgress| [p.evs, p.gaps].concat();
        let (x, y) = (read(s.progress(0.0)), read(card.measure()?));
        // (with bounties an EV can be many pots)
        let size = x.iter().fold(pot, |size, v| size.max(v.abs()));
        let apart = far(&x, &y) / size * 100.0;
        most = most.max(apart);
        // (in small numbers the reaches have 16 bits, and the CPU's copy of a
        // card's numbers may have 16 too)
        let limit = match (storage, kept.step) {
            (Storage::F32, 0.0) => 0.001,
            _ => 0.01,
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
            let full = learned(&cpu).map(|of| of.in_full(kept.squares));
            for (p, [regrets, sums]) in full.into_iter().enumerate() {
                (cpu.regrets[p], cpu.strat[p]) = (regrets, sums);
            }
            cpu.storage = Storage::F32;
        }
    }
    same_measure(&mut card, &cpu, "at the start").map_err(named)?;
    let small = storage == Storage::Compressed || kept.step > 0.0;
    let plain = learned(&cpu).map(|of| !small || of.plain());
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
    Ok(format!(
        "{side_game}{} cards, {} x {} x {} hands, {} spots, {storage:?} {algo:?}, {}: {told}, \
         measured {most:.1e}% apart; {done}",
        host.spot.board.len(),
        host.spot.hands[0].len(),
        host.spot.hands[1].len(),
        host.spot.hands[2].len(),
        host.spot.tree.nodes.len(),
        kept.plan,
    ))
}

#[test]
#[ignore = "takes minutes; see the top of this file"]
fn random_three_way_games_match_the_cpu() {
    play_all(play);
}
