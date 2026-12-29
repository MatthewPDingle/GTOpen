//! other-solver SPOT.txt OUT.json: solves the spot with postflop-solver and writes what every hand is worth and does at
//! the start. SPOT.txt has a `name = value` on each line, as compare.mjs writes them.

use postflop_solver::*;
use std::collections::HashMap;

/// Above this many bytes the solver keeps 16-bit numbers in place of 32-bit ones.
const MOST: u64 = 5_000_000_000;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let text = std::fs::read_to_string(&args[1]).unwrap();
    let spot: HashMap<&str, &str> = text.lines().filter_map(|l| l.split_once('=')).map(|(k, v)| (k.trim(), v.trim())).collect();
    let word = |name: &str| *spot.get(name).unwrap_or(&"");
    let number = |name: &str| word(name).parse::<f64>().unwrap_or(0.0);

    let board = word("board");
    let card = |i: usize| board.get(2 * i..2 * i + 2).map_or(NOT_DEALT, |c| card_from_str(c).unwrap());
    let cards = CardConfig {
        range: [word("oop").parse().unwrap(), word("ip").parse().unwrap()],
        flop: flop_from_str(&board[..6]).unwrap(),
        turn: card(3),
        river: card(4),
    };
    let sizes = |street: &str| {
        let both = BetSizeOptions::try_from((word(&format!("{street}.bet")), word(&format!("{street}.raise")))).unwrap();
        [both.clone(), both]
    };
    let no_donk_bets = || Some(DonkSizeOptions::try_from("").unwrap());
    let tree = TreeConfig {
        initial_state: match board.len() {
            6 => BoardState::Flop,
            8 => BoardState::Turn,
            _ => BoardState::River,
        },
        starting_pot: number("pot") as i32,
        effective_stack: number("stack") as i32,
        rake_rate: number("rake") / 100.0,
        rake_cap: number("cap"),
        flop_bet_sizes: sizes("flop"),
        turn_bet_sizes: sizes("turn"),
        river_bet_sizes: sizes("river"),
        turn_donk_sizes: no_donk_bets(),
        river_donk_sizes: no_donk_bets(),
        // no sizes of its own: the tree has those of the spot and nothing else
        add_allin_threshold: 0.0,
        force_allin_threshold: 0.0,
        merging_threshold: 0.0,
    };

    let mut game = PostFlopGame::with_config(cards, ActionTree::new(tree).unwrap()).unwrap();
    game.allocate_memory(game.memory_usage().0 > MOST);
    let target = number("pot") * number("target") / 100.0;
    let gap = solve(&mut game, 5000, target as f32, false);

    game.back_to_root();
    game.cache_normalized_weights();
    let strategy = game.strategy();
    let actions: Vec<String> = game.available_actions().iter().map(|a| format!("\"{a:?}\"")).collect();
    let players: Vec<String> = (0..2)
        .map(|p| {
            let names = holes_to_strings(game.private_cards(p)).unwrap();
            let (weights, evs, equities) = (game.normalized_weights(p), game.expected_values(p), game.equity(p));
            let hands: Vec<String> = (0..names.len())
                .filter(|&i| weights[i] > 0.0)
                .map(|i| {
                    let plays: Vec<String> = (0..if p == game.current_player() { actions.len() } else { 0 })
                        .map(|a| strategy[i + a * names.len()].to_string())
                        .collect();
                    format!("\"{}\":[{},{},{},[{}]]", names[i], weights[i], evs[i], equities[i], plays.join(","))
                })
                .collect();
            format!("{{{}}}", hands.join(","))
        })
        .collect();
    let out = format!("{{\"gap\":{gap},\"actions\":[{}],\"players\":[{}]}}\n", actions.join(","), players.join(","));
    std::fs::write(&args[2], out).unwrap();
}
