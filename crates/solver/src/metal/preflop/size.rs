//! What a game takes on the GPU and whether the GPU is the faster engine for
//! it, from the counts of `estimate_tree`: the Lab's page says both before a
//! game is built.

use std::sync::OnceLock;

use super::{nets::Sizes, Device};
use crate::{
    metal::untouched_bytes,
    preflop::{equity::NUM_CLASSES, metal_plan, PreflopConfig, PreflopSolver, TreeEstimate},
    side_game::SideGame,
};

/// The least nodes times pairs of seats (each seat with each other) that go to
/// the GPU. A round there takes 0.4 ms for two seats and 1 ms for three however
/// small the game is, and what the processor has to do grows with both: pots
/// of more players cost it many times those of two.
/// `examples/preflop_metal_bench.rs` measures it.
const WORTHWHILE: u64 = 1_000;

/// Whether a game is big enough for the GPU to be the faster engine.
pub fn worthwhile(nodes: usize, seats: usize) -> bool {
    (nodes * seats * (seats - 1)) as u64 >= WORTHWHILE
}

/// Why the GPU does not take a game however much memory is free, if it does
/// not, from the counts of `estimate_tree`.
pub fn refused(est: &TreeEstimate) -> Option<&'static str> {
    metal_plan::refused(est.gpu.most_actions as usize)
}

/// GPU memory macOS recommends a program to use at most, in bytes: more than
/// `metal::budget` gives while other things are in memory. None without an
/// Apple silicon GPU.
pub fn most() -> Option<u64> {
    static MOST: OnceLock<Option<u64>> = OnceLock::new();
    *MOST.get_or_init(|| Device::open("").ok().map(|d| d.working_set()))
}

/// Bytes of GPU buffers a new game takes beside the CPU's copy, to a few
/// percent. (`bytes_of` counts them once the game is laid out.) The leaf nets
/// are in it, though a game may go without them where it only just fits.
pub fn need_of(cfg: &PreflopConfig, est: &TreeEstimate) -> u64 {
    const NC: u64 = NUM_CLASSES as u64;
    let (seats, g) = (cfg.positions.len() as u64, &est.gpu);
    // (a side game is priced as payouts are, but a prize for 7-2 comes on top of
    // the chips)
    let sevens = matches!(cfg.side_game, Some(SideGame::SevenDeuce { .. })) as u64;
    let payouts = (cfg.icm.is_some() || cfg.side_game.is_some() && sevens == 0) as u64;
    let edges = est.nodes.saturating_sub(1);
    let ends = est.nodes - est.action_nodes;
    let reaches = seats + edges;
    let values = 1 + ends + g.level_widths[0] + g.level_widths[1];
    let [two, three] = match (cfg.realization.as_str(), &cfg.leaf_net_3p) {
        ("leafnet", Some(_)) => [g.leaf_terminals, g.leaf3_terminals],
        ("leafnet", None) => [g.leaf_terminals, 0],
        _ => [0, 0],
    };
    let corrections = 2 * two + 3 * three;
    let nets = match two + three {
        0 => 0,
        _ => Sizes::named(cfg).bytes([two as usize, three as usize]),
    };
    // Two players all in, and others who folded: a row each for how often they
    // split, or fewer, unless prizes go by chips.
    let all_ins =
        g.heads_up_terminals - g.leaf_terminals + g.side_pot_terminals - g.side_pot_multiway;
    let splits = match &cfg.icm {
        Some(icm) => icm.may_split(seats as usize),
        None => payouts > 0,
    };
    let ties = if splits && seats > 2 { all_ins } else { 0 };
    // (with blockers a row of its own says how many deals each of them stands for)
    let rows = (1 + cfg.card_removal as u64) * (reaches * payouts + ties);
    // all in numbers of four bytes
    let blocks = NC * (reaches + rows + values + corrections);
    let weights =
        reaches * (1 + 13 * cfg.card_removal as u64) + est.nodes * cfg.folded_cards as u64;
    let tree = est.nodes * (8 + seats) + edges * (2 + payouts) + est.action_nodes * (1 + seats);
    // terminals as each seat sees them: a pot of several has half of the
    // seats that could be in it
    let two = ends - g.multiway_terminals;
    let plays = 2 * two + g.multiway_terminals * (3 + seats) / 2;
    let whole = payouts + sevens > 0;
    let sees = if whole { ends * seats } else { plays };
    let prizes = payouts * (sees * 8 + ends * 15 + plays * (4 + 2 * seats)) + sevens * ends * 10;
    let numbers = 2 * est.arena_len + blocks + weights + tree + 5 * sees + 4 * plays + prizes;
    4 * numbers + TABLES + nets
}

/// What the models, locks and trust dial of a game add to that.
pub fn policy_bytes(s: &PreflopSolver) -> u64 {
    4 * metal_plan::policy_numbers(s)
}

/// What the CPU's copy of a game will still take of the memory that is free, in
/// bytes: see `metal::copy_to_come`.
pub fn copy_to_come(s: &PreflopSolver) -> u64 {
    let (regrets, sums) = metal_plan::arenas(s);
    untouched_bytes(regrets) + untouched_bytes(sums)
}

/// The equity tables, what prices pots of three and the deck, in bytes.
pub(super) const TABLES: u64 = 3_000_000;
