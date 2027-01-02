//! Four players after the flop on the processor: checks terminal payoffs and
//! compatible mass directly against an exhaustive four-hand deal oracle across
//! rake, side pots, ICM prizes, PKO bounties, shared cards, and wide ranges.

use std::collections::HashSet;

use solver::{
    cards::{card_mask, parse_cards},
    evaluator::evaluate7,
    icm::{
        bounty::Bounties,
        postflop::{IcmPricer, PostflopIcm},
    },
    multiway4::{
        eval::{compatible_mass, terminal_cfv},
        tree::{Kind, Node},
        Mw4Spot, Mw4SpotConfig, Mw4TreeConfig, NP,
    },
    parse_sizes,
};

/// About 20 hands each, some of them in two ranges.
const FEW: [&str; NP] = [
    "AA,KK,76s,A5s:0.4",
    "QQ,JTs,AKs,99",
    "JJ,87s,AQs,55:0.7",
    "TT,65s,KQs,44",
];
/// The same hands in several ranges, and one card in all hands of the second.
const SHARED: [&str; NP] = [
    "AA,AhQh,76s,Ad8d",
    "AhKh,AhJh,Ah5h:0.4",
    "AA,AKs,JTs,QhJh",
    "AhKh,AdKd,88,JTs",
];
const RIVER: &str = "Ks9d4c7h2s";

/// A pot, what each seat has behind, and the same bets and raises everywhere.
fn config(
    board: &str,
    ranges: [&str; NP],
    pot: f64,
    stacks: [f64; NP],
    (bets, raises, max_raises): (&str, &str, u8),
) -> Mw4SpotConfig {
    let [bets, raises] = [bets, raises].map(|sizes| parse_sizes(sizes).unwrap());
    let mut tree = Mw4TreeConfig::uniform(pot, stacks[0], &bets, &raises);
    tree.stacks = stacks;
    tree.allin_threshold = 0.67;
    tree.max_raises = max_raises;
    Mw4SpotConfig::new(board, ranges, tree)
}

/// Five are left and four get a prize.
fn final_table() -> PostflopIcm {
    PostflopIcm {
        before_hand: None,
        payouts: vec![50.0, 30.0, 20.0, 12.0],
        behind: None,
        others: vec![22.0],
        field_groups: vec![],
        bounties: None,
    }
}

/// Sixty are left, 27 get a prize, and half of a bounty is paid in cash.
fn knockout() -> PostflopIcm {
    PostflopIcm {
        before_hand: None,
        payouts: (0..27).map(|k| 30.0 / (k as f64 + 1.0)).collect(),
        behind: None,
        others: vec![15.0, 25.0, 33.0, 47.0, 60.0, 81.0],
        field_groups: vec![solver::preflop::FieldGroup {
            stack: 30.0,
            count: 50,
        }],
        bounties: Some(Bounties {
            start: 2.0,
            seats: vec![9.0, 3.0, 6.0, 4.0],
            elsewhere: 90.0,
            paid: 0.5,
        }),
    }
}

/// From 0 to 1.
fn draw(seed: &mut u64) -> f64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    (*seed >> 11) as f64 / (1u64 << 53) as f64
}

/// What each seat has won or lost at `node`, by the rules at the table: the
/// smallest bet that is still in play is matched by all who put in more, and
/// the best hand among them takes that part of the pot.
fn settle(
    tree: &Mw4TreeConfig,
    pricer: Option<&IcmPricer>,
    node: &Node,
    rank: [u32; NP],
) -> [f64; NP] {
    let mut left = node.put;
    let mut net = node.put.map(|x| -x);
    let mut taker = [0u32; NP];
    let mut parts = vec![];
    while let Some(step) = left.iter().copied().filter(|&x| x > 0.0).reduce(f64::min) {
        let payers: Vec<usize> = (0..NP).filter(|&i| left[i] > 0.0).collect();
        payers.iter().for_each(|&i| left[i] -= step);
        if let [alone] = payers[..] {
            net[alone] += step; // nobody called it
            break;
        }
        let in_play: Vec<usize> = payers
            .iter()
            .copied()
            .filter(|&i| node.live >> i & 1 == 1)
            .collect();
        let best = in_play.iter().map(|&i| rank[i]).max().unwrap();
        let winners: Vec<usize> = in_play
            .iter()
            .copied()
            .filter(|&i| rank[i] == best)
            .collect();
        if in_play.len() > 1 {
            in_play
                .iter()
                .for_each(|&i| taker[i] = winners.iter().map(|w| 1 << w).sum());
        }
        parts.push((step * payers.len() as f64, winners));
    }
    let matched: f64 = parts.iter().map(|part| part.0).sum();
    let mut rake = tree.rake_pct * matched;
    if tree.rake_cap > 0.0 {
        rake = rake.min(tree.rake_cap);
    }
    for (chips, winners) in &parts {
        for &w in winners {
            net[w] += chips * (1.0 - rake / matched) / winners.len() as f64;
        }
    }
    let Some(pricer) = pricer else { return net };
    let start = tree.stacks.map(|s| s + tree.starting_pot / NP as f64);
    let after: Vec<f64> = (0..NP).map(|i| start[i] + net[i]).collect();
    let value = pricer.value(&after, |i| taker[i]);
    std::array::from_fn(|i| value[i])
}

/// For each hand of each seat the weight of the others' hands, and that weight
/// times what the seat wins: over every deal of four hands with no card twice.
fn every_deal(
    spot: &Mw4Spot,
    node: &Node,
    dealt: &[u8],
    reach: &[Vec<f64>; NP],
) -> [Vec<[f64; 2]>; NP] {
    let tree = &spot.config().tree;
    let pricer = tree.icm.as_ref().map(|icm| {
        let start = tree.stacks.map(|s| s + tree.starting_pot / NP as f64);
        IcmPricer::new(icm, start.to_vec())
    });
    let board = [&parse_cards(&spot.config().board).unwrap()[..], dealt].concat();
    let blocked = board.iter().fold(0, |mask, &c| mask | card_mask(c));
    let held: [Vec<(usize, u64, u32, f64)>; NP] = std::array::from_fn(|p| {
        let hands = spot.hands()[p].iter().enumerate();
        let hands = hands.filter(|(_, h)| h.mask & blocked == 0);
        hands
            .map(|(i, h)| {
                let rank = evaluate7(&[&board[..], &[h.c1, h.c2]].concat());
                (i, h.mask, rank, reach[p][i])
            })
            .collect()
    });
    // by who beats whom: how each two of the four hands compare
    let mut prices: Vec<Option<[f64; NP]>> = vec![None; 729];
    let mut out: [Vec<[f64; 2]>; NP] = std::array::from_fn(|p| vec![[0.0; 2]; reach[p].len()]);
    for &(a, cards_a, rank_a, wa) in &held[0] {
        for &(b, cards_b, rank_b, wb) in &held[1] {
            if cards_a & cards_b != 0 {
                continue;
            }
            let two = cards_a | cards_b;
            for &(c, cards_c, rank_c, wc) in &held[2] {
                if two & cards_c != 0 {
                    continue;
                }
                let three = two | cards_c;
                for &(d, cards_d, rank_d, wd) in &held[3] {
                    if three & cards_d != 0 {
                        continue;
                    }
                    let rank = [rank_a, rank_b, rank_c, rank_d];
                    let mut order = 0;
                    for i in 0..NP {
                        for j in 0..i {
                            order = 3 * order + (rank[i].cmp(&rank[j]) as i8 + 1) as usize;
                        }
                    }
                    let price = prices[order]
                        .get_or_insert_with(|| settle(tree, pricer.as_ref(), node, rank));
                    let others = [wb * wc * wd, wa * wc * wd, wa * wb * wd, wa * wb * wc];
                    for (p, i) in [a, b, c, d].into_iter().enumerate() {
                        out[p][i][0] += others[p];
                        out[p][i][1] += others[p] * price[p];
                    }
                }
            }
        }
    }
    out
}

/// What the ends that were checked had in them.
#[derive(Default, Debug)]
struct Seen {
    ends: usize,
    numbers: usize,
    /// By how many are still in: folds of the others, then showdowns.
    folds: [usize; NP + 1],
    showdowns: [usize; NP + 1],
    /// Hands the board or the others' hands leave no deal for.
    blocked: usize,
    side_pots: usize,
    /// The most a number is off, in chips, and as a share of the most it could be.
    off: f64,
    share: f64,
}

/// Compares `compatible_mass` and `terminal_cfv` with `every_deal` at the ends
/// of a spot, for every seat. `most` ends of each kind: who is still in, and
/// whether it is a showdown.
fn check(config: Mw4SpotConfig, dealt: &str, most: usize, seed: &mut u64) -> Seen {
    let spot = Mw4Spot::new(config).unwrap();
    let dealt = parse_cards(dealt).unwrap();
    let board = spot.board_id(&dealt).unwrap();
    let street = parse_cards(&spot.config().board).unwrap().len() + dealt.len() - 3;
    let mut seen = Seen::default();
    let mut bets = HashSet::new();
    let mut of_a_kind = [[0; 16]; 2];
    for (id, node) in spot.tree().nodes.iter().enumerate() {
        let shown = node.kind == Kind::Showdown;
        if !(shown || node.kind == Kind::Fold)
            || node.street as usize != street
            || of_a_kind[usize::from(shown)][node.live as usize] >= most
            || !bets.insert((node.live, node.put.map(f64::to_bits)))
        {
            continue;
        }
        of_a_kind[usize::from(shown)][node.live as usize] += 1;
        // Many hands take another way, and some hardly ever come here.
        let reach: [Vec<f64>; NP] = std::array::from_fn(|p| {
            let some = |_: &_| match draw(seed) {
                x if x < 0.3 => 0.0,
                x if x < 0.4 => 1e-30 * x,
                x => x,
            };
            spot.hands()[p].iter().map(some).collect()
        });
        let want = every_deal(&spot, node, &dealt, &reach);
        let whole = reach.each_ref().map(|w| w.iter().sum::<f64>());
        for (p, want) in want.iter().enumerate() {
            let by_seat = reach.each_ref().map(|w| &w[..]);
            let mass = compatible_mass(&spot, board, p, by_seat).unwrap();
            let mut got = vec![f64::NAN; mass.len()];
            terminal_cfv(&spot, id, board, p, by_seat, &mut got).unwrap();
            let all: f64 = (0..NP).filter(|&o| o != p).map(|o| whole[o]).product();
            let price = want
                .iter()
                .map(|&[w, v]| if w > 0.0 { v.abs() / w } else { 0.0 });
            let price = price.fold(1.0, f64::max);
            for (h, &[weight, value]) in want.iter().enumerate() {
                assert!(mass[h].is_finite() && got[h].is_finite());
                if weight == 0.0 {
                    assert_eq!((mass[h], got[h]), (0.0, 0.0), "a hand no deal is left for");
                    seen.blocked += 1;
                }
                let off = (got[h] - value).abs();
                let share = (off / price).max((mass[h] - weight).abs()) / all;
                assert!(
                    share < 1e-12,
                    "seat {p} hand {h}: {} for {value}, {node:?}",
                    got[h]
                );
                seen.off = seen.off.max(off);
                seen.share = seen.share.max(share);
                seen.numbers += 2;
            }
        }
        seen.ends += 1;
        let left = node.live.count_ones() as usize;
        if shown {
            seen.showdowns[left] += 1;
        } else {
            seen.folds[left] += 1;
        }
        let mut puts: Vec<u64> = (0..NP)
            .filter(|&i| node.live >> i & 1 == 1)
            .map(|i| node.put[i].to_bits())
            .collect();
        puts.sort_unstable();
        puts.dedup();
        seen.side_pots += usize::from(puts.len() > 2);
    }
    eprintln!("{:?}: {seen:?}", spot.config().board);
    seen
}

/// Stacks of four different sizes and bets of half the pot or all in: every
/// way to share the money comes up, with two, three and four players left.
const SHORT: [f64; NP] = [7.0, 18.0, 12.0, 25.0];

fn all_kinds(seen: &Seen) {
    assert!(seen.folds[1] > 0 && seen.showdowns[2..].iter().all(|&n| n > 0));
    assert!(seen.side_pots > 0);
}

#[test]
fn chips_with_rake_and_side_pots_against_every_deal() {
    let seed = &mut 11;
    let mut raked = config(RIVER, FEW, 10.0, SHORT, ("50 a", "a", 1));
    raked.tree.rake_pct = 0.05;
    raked.tree.rake_cap = 1.5;
    all_kinds(&check(raked, "", 4, seed));
    // Many hands tie here, on the second board all of them do.
    for board in ["9h9d8c8s2c", "AsKdQcJhTs"] {
        let cfg = config(board, FEW, 10.0, SHORT, ("a", "", 0));
        check(cfg, "", 2, seed);
    }
    // The first seat's hands with the ace of hearts leave the second none.
    let seen = check(
        config(RIVER, SHARED, 10.0, SHORT, ("a", "", 0)),
        "",
        4,
        seed,
    );
    assert!(seen.blocked > 100);
    // The river card takes hands away from all four, and with it an ace.
    let mut turn = config("Ks9d4c7h", FEW, 10.0, SHORT, ("a", "", 0));
    turn.dead = "6d".into();
    let seen = check(turn, "As", 2, seed);
    assert!(seen.blocked > 100);
}

#[test]
fn prizes_against_every_deal() {
    let seed = &mut 12;
    // Even stacks have one pot, uneven ones nested pots.
    for (stacks, icm) in [([18.0; NP], final_table()), (SHORT, final_table())] {
        for board in [RIVER, "9h9d8c8s2c"] {
            let mut cfg = config(board, FEW, 10.0, stacks, ("a", "", 0));
            cfg.tree.icm = Some(icm.clone());
            check(cfg, "", 2, seed);
        }
    }
}

#[test]
fn bounties_against_every_deal() {
    let seed = &mut 13;
    let mut cfg = config(RIVER, FEW, 10.0, SHORT, ("50 a", "a", 1));
    cfg.tree.icm = Some(knockout());
    all_kinds(&check(cfg, "", 3, seed));
    for (ranges, stacks) in [(FEW, [18.0; NP]), (SHARED, SHORT)] {
        let mut cfg = config("9h9d8c8s2c", ranges, 10.0, stacks, ("a", "", 0));
        cfg.tree.icm = Some(knockout());
        check(cfg, "", 2, seed);
    }
}

/// Enough hands for the tables made for wide ranges.
#[test]
#[cfg_attr(debug_assertions, ignore = "slow in debug")]
fn wide_ranges_against_every_deal() {
    let wide = [
        "TT+,AQs+,KQs,AKo,76s,65s,J9s",
        "88+,AJs+,KQs,QJs,AKo,54s",
        "99-QQ,ATs+,KJs+,QJs,AQo,87s",
        "77-JJ,A9s-AQs,KTs+,JTs,T9s,KQo",
    ];
    let seed = &mut 14;
    for (board, icm) in [
        (RIVER, None),
        ("9h9d8c8s2c", None),
        (RIVER, Some(knockout())),
        ("9h9d8c8s2c", Some(final_table())),
    ] {
        let mut cfg = config(board, wide, 10.0, SHORT, ("a", "", 0));
        if icm.is_none() {
            cfg.tree.rake_pct = 0.04;
        }
        cfg.tree.icm = icm;
        let seen = check(cfg, "", 1, seed);
        assert!(seen.showdowns[2..].iter().all(|&n| n > 0));
    }
}
