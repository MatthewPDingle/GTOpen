//! `Solver::bet_reasons` reads the tree and adds up in a way of its own, made
//! for speed (`reasons_walk`). Here every number it adds up is held
//! against the plain walk it stands in for, `Solver::traverse_ends_against`, to
//! the last bit. (Whether the split itself is right is for `reasons.rs` and
//! `src/multiway/reasons_tests.rs`: they work it out from its definition.)

use std::sync::Arc;

use solver::{
    best_response::{Ends, ReplyPolicy, ENDS},
    game::{Dealt, HandInfo},
    icm::postflop::PostflopIcm,
    multiway::{reasons::MwReasonsView, MwSolver, MwSpot, MwSpotConfig, MwTreeConfig},
    query::{HandEdit, LockMode, PathStep},
    reasons::{ReasonsHand, ReasonsPlan, ReasonsView},
    seven_deuce::SevenDeucePrize,
    tree::{parse_sizes, Action, StreetSizing, TreeConfig},
    Solver, Spot, SpotConfig, Storage,
};

fn act(index: usize) -> PathStep {
    PathStep::Action { index }
}

fn card(card: &str) -> PathStep {
    PathStep::Card { card: card.into() }
}

fn sizing(bet: &str, raise: &str) -> StreetSizing {
    StreetSizing {
        bet: parse_sizes(bet).unwrap(),
        raise: parse_sizes(raise).unwrap(),
        donk: vec![],
    }
}

/// Betting and raising on every street the board leaves, with rake.
fn config(board: &str) -> SpotConfig {
    SpotConfig {
        board: board.into(),
        range_oop: "QQ-88,AQs:0.6,ATs,KQs,JTs,98s,AQo:0.4".into(),
        range_ip: "AA-JJ,77,AKs,AJs,KQs:0.7,QJs,76s,AKo".into(),
        tree: TreeConfig {
            starting_pot: 20.0,
            effective_stack: 90.0,
            rake_pct: 0.05,
            rake_cap: 2.0,
            oop: [sizing("33", "60"), sizing("66", "60"), sizing("66", "60")],
            ip: [sizing("50", "60"), sizing("50", "60"), sizing("66", "60")],
            ..Default::default()
        },
    }
}

fn solved_in(config: SpotConfig, rounds: usize, storage: Storage) -> Solver {
    let mut s = Solver::with_storage(Arc::new(Spot::new(config).unwrap()), storage);
    (0..rounds).for_each(|_| s.iterate());
    s.ensure_symmetric();
    s
}

fn solved(config: SpotConfig, rounds: usize) -> Solver {
    solved_in(config, rounds, Storage::F32)
}

/// How many hands go down the tree together in a plain walk.
const TOGETHER: usize = 32;

/// The walks a split is made of, the plain way.
struct Plain<'a> {
    s: &'a Solver,
    plan: &'a ReasonsPlan,
    node: u32,
    dealt: Dealt,
    /// The other player's reach at the decision.
    reach: Vec<f32>,
    /// The line after the base action, then one per reply to the explained
    /// one: where it starts, and the other player's reach there.
    lines: Vec<(u32, Vec<f32>)>,
    policy: ReplyPolicy,
}

impl Plain<'_> {
    fn new<'a>(s: &'a Solver, path: &[PathStep], plan: &'a ReasonsPlan) -> Plain<'a> {
        let tree = &s.spot.tree;
        let walk = s.walk_path(path).unwrap();
        let node = &tree.nodes[walk.node_idx as usize];
        let child = |a: usize| tree.children[node.children_start as usize + a];
        let (base, target) = (child(plan.base), child(plan.target));
        let reach = walk.reach[1 - plan.player].clone();
        let mut lines = vec![(base, reach.clone())];
        if plan.closes {
            lines.push((target, reach.clone()));
        } else {
            let to = &tree.nodes[target as usize];
            let sigma = s.average_strategy(target, to);
            for (k, sigma) in sigma.chunks_exact(reach.len()).enumerate() {
                let below = reach.iter().zip(sigma).map(|(r, s)| r * s).collect();
                lines.push((tree.children[to.children_start as usize + k], below));
            }
        }
        let folds = tree.actions[node.actions_start as usize + plan.base] == Action::Fold;
        let mut roots = Vec::new();
        roots.extend((plan.base_solved && !folds).then_some(base));
        roots.extend(plan.target_solved.then_some(target));
        let reaches = vec![&reach[..]; roots.len()];
        let policy = s.best_reply_policy(&roots, plan.player, &reaches, walk.dealt);
        Plain {
            s,
            plan,
            node: walk.node_idx,
            dealt: walk.dealt,
            reach,
            lines,
            policy,
        }
    }

    /// Per line, a row of the other player's hands for each of `hands`.
    fn walk(&self, hands: &[u32]) -> Vec<Vec<Ends>> {
        let walk = |(node, reach): &(u32, Vec<f32>)| {
            let p = self.plan.player;
            self.s
                .traverse_ends_against(*node, p, hands, reach, self.dealt, &self.policy)
        };
        self.lines.iter().map(walk).collect()
    }

    /// What a fold here costs against the holding `h`: the chips put in (or
    /// what losing them does to the prize money), and a 7-2's prize.
    fn given_up(&self, h: &HandInfo) -> f64 {
        let (spot, p) = (&*self.s.spot, self.plan.player);
        let lost = match &spot.icm {
            Some(pay) => pay.lose[p][self.node as usize] as f64,
            None => -spot.tree.nodes[self.node as usize].put[p],
        };
        let ranks = [h.c1 / 4, h.c2 / 4];
        let prize = spot.prize.as_ref().map_or(0.0, |z| {
            let paid = ranks == [5, 0] || ranks == [0, 5];
            if paid && (z.suited || h.c1 % 4 != h.c2 % 4) {
                -z.pay
            } else {
                0.0
            }
        });
        lost + prize
    }

    /// The holdings of a piece, by its first: one and its suit twins.
    fn piece(&self, first: u32) -> Vec<usize> {
        let spot = &*self.s.spot;
        let swaps = if self.s.use_isomorphism {
            spot.perms_fixing(&self.dealt)
        } else {
            vec![0]
        };
        let mut out = Vec::new();
        for k in swaps {
            let twin = spot.hand_perm[1 - self.plan.player][k][first as usize] as usize;
            if !out.contains(&twin) {
                out.push(twin);
            }
        }
        out
    }

    /// How much of the other player's range can be out there with `h`.
    fn beside(&self, h: &HandInfo) -> f64 {
        let theirs = &self.s.spot.hands[1 - self.plan.player];
        let with = |mask: u64| -> f64 {
            let held = theirs.iter().zip(&self.reach);
            let held = held.filter(|(o, _)| o.mask & mask == mask);
            held.map(|(_, &r)| r as f64).sum()
        };
        with(0) - with(1 << h.c1) - with(1 << h.c2) + with(h.mask)
    }
}

/// Every number the page gets of a hand.
fn numbers(h: &ReasonsHand) -> Vec<f32> {
    let mut out = vec![h.reach, h.freq, h.base_freq];
    out.extend(h.gain);
    out.extend(h.parts.iter().flatten());
    let who = h.who.iter().flatten();
    out.extend(who.flat_map(|&(group, x)| [group as f32, x]));
    out.extend(h.how.iter().flatten());
    for &(group, side, often) in &h.kinds {
        out.extend([group as f32, side as f32]);
        out.extend(often);
    }
    out
}

/// The bits of numbers that are all numbers.
fn bits(x: &[f32]) -> Vec<u32> {
    assert!(x.iter().all(|x| x.is_finite()), "{x:?}");
    x.iter().map(|x| x.to_bits()).collect()
}

fn view_bits(view: &ReasonsView) -> Vec<u32> {
    let hands = view.hands.iter().flat_map(|h| bits(&numbers(h)));
    hands.collect()
}

/// `f` with `threads` threads.
fn on_threads<R: Send>(threads: usize, f: impl FnOnce() -> R + Send) -> R {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads);
    pool.build().unwrap().install(f)
}

/// The split at `path` is the plain walk's to the last bit: for every hand, how
/// the pot ends against each piece of the other player's range after the base
/// action and after each reply. All else is made of these. And neither the
/// threads nor the steps nor asking for one hand alone change a bit of the
/// answer. Returns how many hands have a split.
fn check(s: &Solver, path: &[PathStep], base: Option<usize>, target: Option<usize>) -> usize {
    // (on another branch than the one solved the hands go by other names)
    let canon = s.canonical_path(path);
    assert_eq!(format!("{path:?}"), format!("{canon:?}"));
    let plan = s.reasons_plan(path, base, target).unwrap();
    let plain = Plain::new(s, path, &plan);
    let [mine, theirs] = [plan.player, 1 - plan.player].map(|p| &s.spot.hands[p]);
    let groups = s.story_groups(1 - plan.player);

    let view = s.bet_reasons(path, base, target, &groups).unwrap();
    for (threads, turn) in [(1, plan.len()), (3, 17), (2, 1)] {
        let in_steps = on_threads(threads, || {
            let plan = s.reasons_plan(path, base, target).unwrap();
            let mut acc = s.reasons_acc(&plan, &groups).unwrap();
            for from in (0..plan.len()).step_by(turn) {
                let to = (from + turn).min(plan.len());
                s.reasons_step(&plan, from..to, &groups, &mut acc);
            }
            s.reasons_finish(&plan, &acc)
        });
        assert!(view_bits(&in_steps) == view_bits(&view), "{threads} {turn}");
    }

    let hands: Vec<u32> = (0..plan.len() as u32).collect();
    let mut lines = Vec::new();
    let mut seen = 0;
    for (i, hand) in view.hands.iter().enumerate() {
        if i % TOGETHER == 0 {
            lines = plain.walk(&hands[i..(i + TOGETHER).min(hands.len())]);
        }
        let (one, against) = s.reasons_one(&plan, i, &groups).unwrap();
        assert_eq!(bits(&numbers(&one)), bits(&numbers(hand)), "{}", hand.combo);
        if hand.gain.is_none() {
            assert!(against.is_empty(), "{}", hand.combo);
            continue;
        }
        seen += 1;
        let all = plain.beside(&mine[i]);
        // every holding that can be out there is in it
        let out = theirs.iter().zip(&plain.reach);
        let out = out.filter(|(o, &r)| r > 1e-9 && o.mask & mine[i].mask == 0);
        assert_eq!(against.len(), out.count(), "{}", hand.combo);
        for a in &against {
            let holding = &theirs[a.hand as usize];
            let given_up = plain.given_up(holding);
            for (line, got) in std::iter::once(&a.base).chain(&a.after).enumerate() {
                let row = &lines[line][i % TOGETHER * theirs.len()..][..theirs.len()];
                // Only the twins' sum is what the hand gets against them: where
                // they share the branch of a card, so do their numbers.
                let mut want = [[0f64; 2]; ENDS];
                for twin in plain.piece(a.piece) {
                    for (want, [often, worth]) in want.iter_mut().zip(row[twin]) {
                        want[0] += often;
                        want[1] += worth - given_up * often;
                    }
                }
                let want = want.map(|x| x.map(|x| x / all));
                let bits = |e: &Ends| e.map(|x| x.map(f64::to_bits));
                assert!(want.iter().flatten().all(|x| x.is_finite()));
                assert_eq!(
                    bits(got),
                    bits(&want),
                    "{} against {}, line {line}: {got:?}, plainly {want:?}",
                    hand.combo,
                    solver::combo_to_string(holding.c1, holding.c2)
                );
            }
            assert_eq!(a.after.len() + 1, lines.len());
        }
    }
    seen
}

/// `check` at each kind of decision the first street has: a bet against a
/// check, first to act and after a check, then facing a bet a raise against
/// the call and the call against the fold, where the call ends the betting.
fn check_decisions(s: &Solver, before: &[PathStep]) {
    let at = |more: &[PathStep]| [before, more].concat();
    assert!(check(s, &at(&[]), None, None) > 20);
    assert!(check(s, &at(&[act(0)]), None, None) > 20);
    assert!(check(s, &at(&[act(0), act(1)]), None, None) > 20);
    assert!(check(s, &at(&[act(0), act(1)]), Some(0), Some(1)) > 20);
}

#[test]
fn a_turn_and_its_rivers_with_no_suit_alike() {
    for storage in [Storage::F32, Storage::Compressed] {
        let s = solved_in(config("Ks8h4d2c"), 40, storage);
        assert_eq!(s.spot.suit_perms.len(), 1);
        check_decisions(&s, &[]);
        check_decisions(&s, &[act(0), act(0), card("3h")]);
        check_decisions(&s, &[act(1), act(1), card("Ad")]);
    }
}

#[test]
fn suits_that_can_be_swapped() {
    for storage in [Storage::F32, Storage::Compressed] {
        let mut s = solved_in(config("Ks8s4s2d"), 40, storage);
        assert_eq!(s.spot.suit_perms.len(), 2);
        check_decisions(&s, &[]);
        check_decisions(&s, &[act(0), act(0), card("3c")]);
        // and every card's branch walked on its own
        s.use_isomorphism = false;
        check_decisions(&s, &[]);
    }
}

#[test]
fn a_flop_in_one_suit() {
    let s = solved(config("Ks8s4s"), 12);
    assert_eq!(s.spot.suit_perms.len(), 6);
    assert!(check(&s, &[act(0)], None, None) > 20);
    assert!(check(&s, &[act(0), act(1)], Some(0), Some(1)) > 20);
    // a card that leaves two suits alike, then one that leaves none
    let turn = [act(0), act(0), card("2c")];
    assert!(check(&s, &turn, None, None) > 20);
    let river = [&turn[..], &[act(0), act(0), card("2d")]].concat();
    assert!(check(&s, &river, None, None) > 20);
}

#[test]
#[cfg_attr(debug_assertions, ignore = "slow in debug")]
fn a_paired_flop_kept_in_sixteen_bits_and_without_rake() {
    let mut c = config("8s8h3d");
    (c.tree.rake_pct, c.tree.rake_cap) = (0.0, 0.0);
    let s = solved_in(c, 12, Storage::Compressed);
    assert_eq!(s.spot.suit_perms.len(), 2);
    assert!(check(&s, &[], None, None) > 20);
    assert!(check(&s, &[act(0), act(1)], None, None) > 20);
}

#[test]
fn a_flop_of_one_rank() {
    let s = solved(config("4s4h4d"), 12);
    assert_eq!(s.spot.suit_perms.len(), 6);
    assert!(check(&s, &[act(0)], None, None) > 20);
}

/// Any two cards on both sides: as many hands as there can be, more than go
/// down the tree together.
#[test]
#[cfg_attr(debug_assertions, ignore = "slow in debug")]
fn the_widest_ranges() {
    let ranks = "AKQJT98765432";
    let pairs = ranks.chars().map(|r| format!("{r}{r}"));
    let unpaired = ranks.char_indices().flat_map(|(at, high)| {
        let low = ranks[at + 1..].chars();
        low.map(move |low| format!("{high}{low}"))
    });
    let any = pairs.chain(unpaired).collect::<Vec<_>>().join(",");
    let mut c = config("Ks8h4d2c3h");
    (c.range_oop, c.range_ip) = (any.clone(), any);
    let s = solved(c, 40);
    assert_eq!(s.spot.hands[0].len(), 47 * 46 / 2);
    assert_eq!(check(&s, &[], None, None), 47 * 46 / 2);
    assert_eq!(check(&s, &[act(0), act(1)], None, None), 47 * 46 / 2);
}

/// So few hands that one thread does them all.
#[test]
fn a_handful_of_hands() {
    for board in ["Ks8h4d2c3h", "Ks8s4s2d"] {
        let mut c = config(board);
        (c.range_oop, c.range_ip) = ("AKs,QQ".into(), "KQs,JJ".into());
        let s = solved(c, 40);
        for path in [&[][..], &[act(0)], &[act(0), act(1)]] {
            assert!(check(&s, path, None, None) > 5);
        }
        assert!(check(&s, &[act(0), act(1)], Some(0), Some(1)) > 5);
        // one hand asked for with labels that do not fit is refused
        let plan = s.reasons_plan(&[], None, None).unwrap();
        let labels = s.story_groups(1 - plan.player);
        assert!(s.reasons_one(&plan, 0, &labels).is_ok());
        assert!(s.reasons_one(&plan, 0, &labels[1..]).is_err());
        let too_many = vec![u16::MAX; labels.len()];
        assert!(s.reasons_one(&plan, 0, &too_many).is_err());
    }
}

/// Where only a check is left, and where the money is in before the river.
#[test]
#[cfg_attr(debug_assertions, ignore = "slow in debug")]
fn streets_without_betting() {
    let mut c = config("Ks8h4d");
    c.tree.effective_stack = 25.0;
    c.tree.oop = [sizing("100", ""), sizing("", ""), sizing("100", "")];
    c.tree.ip = [sizing("100", "150"), sizing("", ""), sizing("", "")];
    for rows in [None, Some(true)] {
        c.tree.single_action_rows = rows;
        let s = solved(c.clone(), 12);
        assert!(check(&s, &[], None, None) > 20);
        assert!(check(&s, &[act(0)], None, None) > 20);
        assert!(check(&s, &[act(0), act(1)], Some(0), Some(1)) > 20);
    }
}

fn every_hand(s: &Solver, p: usize, freqs: &[f32]) -> LockMode {
    let edit = |h: &HandInfo| HandEdit {
        combo: solver::combo_to_string(h.c1, h.c2),
        freqs: freqs.to_vec(),
    };
    LockMode::Hands {
        edits: s.spot.hands[p].iter().map(edit).collect(),
    }
}

/// After an action the range hardly takes the hand keeps its average play,
/// which mixes: more than one way for a hand to come to an end.
#[test]
fn lines_the_range_hardly_plays() {
    for (freqs, unsolved) in [([0.01, 0.99], 0), ([0.99, 0.01], 1)] {
        for board in ["Ks8h4d2c", "Ks8s4s2d"] {
            let mut s = solved(config(board), 40);
            let lock = every_hand(&s, 1, &freqs);
            s.lock_node(&[act(0)], lock, "one way".into()).unwrap();
            s.ensure_symmetric();
            let plan = s.reasons_plan(&[act(0)], None, None).unwrap();
            assert_eq!(plan.unsolved(), [unsolved]);
            assert!(check(&s, &[act(0)], None, None) > 20);
        }
    }
}

/// Locks behind the decision, on both players, and a fit that still runs.
#[test]
fn locks_and_fits_behind_the_decision() {
    let mut s = solved(config("Ks8s4s2d"), 40);
    let facing = [act(0), act(1)];
    let fold_more = LockMode::Range {
        freqs: vec![0.6, 0.3, 0.1],
    };
    s.lock_node(&facing, fold_more, "folds".into()).unwrap();
    let river = [act(0), act(0), card("3c")];
    let mix = every_hand(&s, 0, &[0.7, 0.3]);
    s.lock_node(&river, mix, "mixes".into()).unwrap();
    let after_bet = [act(0), act(1), act(1), card("3c"), act(0)];
    let mix = every_hand(&s, 1, &[0.55, 0.45]);
    s.lock_node(&after_bet, mix, "mixes".into()).unwrap();
    s.add_fit(&[act(1)], &[0.5, 0.4, 0.1], "fit".into())
        .unwrap();
    s.ensure_symmetric();
    assert!(s.has_fits());
    assert!(check(&s, &[], None, None) > 20);
    assert!(check(&s, &[act(0)], None, None) > 20);
    s.use_isomorphism = false;
    assert!(check(&s, &[act(0)], None, None) > 20);
}

#[test]
fn tournament_prizes() {
    let mut c = config("Ks8h4d2c");
    (c.tree.rake_pct, c.tree.rake_cap) = (0.0, 0.0);
    c.tree.icm = Some(PostflopIcm {
        payouts: vec![50.0, 30.0, 20.0],
        behind: Some(vec![120.0, 90.0]),
        others: vec![60.0, 30.0],
        field_groups: vec![],
        bounties: None,
    });
    let s = solved(c, 40);
    assert!(s.spot.icm.is_some());
    check_decisions(&s, &[]);
}

/// What a 7-2 wins or costs goes with the two hands.
#[test]
fn a_seven_deuce_prize() {
    let mut c = config("Ks8s4s2d");
    c.range_oop += ",72o,72s,77";
    c.range_ip += ",72o,A2s";
    c.tree.seven_deuce = Some(SevenDeucePrize {
        gain: 25.0,
        pay: 5.0,
        suited: false,
    });
    let s = solved(c, 40);
    assert!(s.spot.prize.as_ref().unwrap().in_play());
    check_decisions(&s, &[]);
}

/// Every number of a split with three players.
fn three_bits(view: &MwReasonsView) -> Vec<u32> {
    let mut out = Vec::new();
    for h in &view.hands {
        out.extend([h.reach, h.freq, h.base_freq]);
        out.extend(h.gain);
        for g in &h.groups {
            out.extend([g.often, g.raised, g.gain, g.ahead, g.ties, g.folds_better]);
            out.extend(g.ev.into_iter().chain(g.base_ev));
            let kinds = g.kinds.iter();
            out.extend(kinds.flat_map(|&(o, group, x)| [o as f32, group as f32, x]));
        }
    }
    bits(&out)
}

/// With three players the river's split is worked out side by side, if there
/// are more than a few hands: how many threads there are changes nothing. (That
/// it is what one walk gives is checked in `src/multiway/reasons.rs`.)
#[test]
fn three_players_on_any_number_of_threads() {
    let few = ["AA,K9s,QJs,87s", "QQ,99,AKs,T8s", "TT,77,KQs,A9s"];
    let more = ["AA-TT,K9s+,QJs,AQo", "QQ-88,AKs,T8s+,AJo", "TT-66,A9s+,KQo"];
    let river = "Ks8h4d2c3h";
    for (board, ranges, rounds) in [(river, few, 60), (river, more, 60), ("Ks8s4s2d", few, 12)] {
        let bets = parse_sizes("66").unwrap();
        let config = MwSpotConfig {
            board: board.into(),
            ranges: ranges.map(String::from),
            tree: MwTreeConfig::uniform(30.0, 90.0, &bets, &parse_sizes("80").unwrap()),
            seats: None,
        };
        let spot = Arc::new(MwSpot::new(config).unwrap());
        let mut s = MwSolver::new(spot, Storage::F32);
        (0..rounds).for_each(|_| s.iterate());
        s.ensure_symmetric();
        let labels = std::array::from_fn(|p| {
            let hands = 0..s.spot.hands[p].len() as u16;
            hands.map(|i| i / 3).collect::<Vec<u16>>()
        });
        for path in [&[][..], &[act(0)], &[act(1)], &[act(0), act(1)]] {
            let split = |threads: usize, turn: usize| {
                on_threads(threads, || {
                    let plan = s.reasons_plan(path, None, None).unwrap();
                    let mut acc = s.reasons_acc(&plan, &labels).unwrap();
                    for from in (0..plan.len()).step_by(turn) {
                        s.reasons_step(&plan, from..(from + turn).min(plan.len()), &mut acc);
                    }
                    s.reasons_finish(&plan, acc)
                })
            };
            let alone = split(1, 1);
            assert!(alone.hands.iter().filter(|h| h.gain.is_some()).count() > 10);
            for (threads, turn) in [(2, 5), (4, usize::MAX / 2)] {
                assert!(three_bits(&split(threads, turn)) == three_bits(&alone));
            }
        }
    }
}
