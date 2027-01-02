//! Browsing a three-player solution: walk an action/card path, then
//! summarize the node for the Browse page in the same shape the heads-up
//! solver answers with (`crate::query::NodeView`), for three players.

use serde::Serialize;

use super::{
    eval::{compatible_mass, showdown_equity},
    solver::{Dealt, MwSolver},
    tree::{MwNode, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, NP},
};
use crate::{
    cards::*,
    query::{
        ActionView, ExploitHandView, ExploitView, HandView, HistoryStep, PathStep, PlayerView,
        Prices,
    },
    tree::{Action, SENTINEL},
};

/// A node of a three-player solve, shaped like the heads-up `NodeView`.
#[derive(Debug, Clone, Serialize)]
pub struct MwNodeView {
    pub node_type: String,
    pub street: u8,
    pub board: Vec<String>,
    pub pot: f64,
    /// What winning that pot is worth to each player, in the units of the
    /// EVs, where that is not the pot itself (`pot_worth`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worth: Option<[f64; NP]>,
    pub put: [f64; NP],
    /// Players who have not folded.
    pub live: [bool; NP],
    pub player: Option<u8>,
    pub actions: Vec<ActionView>,
    /// What each action leads to: "action" (this street goes on), "chance"
    /// (the next card), "terminal_fold" or "terminal_showdown".
    pub next: Vec<String>,
    /// Chance nodes: cards that can come next.
    pub available_cards: Option<Vec<String>>,
    pub players: [PlayerView; NP],
    pub locked: bool,
    /// One entry per node along the path, plus the current node (chosen=None).
    pub history: Vec<HistoryStep>,
    /// EVs left out because the subtree is too big to evaluate on the CPU
    /// while browsing: "others" (only the player to act has EVs) or "all".
    pub ev_skipped: Option<&'static str>,
}

/// Arena entries above which root-street EVs are skipped while browsing (one
/// pass over this many takes several seconds). One pass gives one player's
/// EVs, so all three players get theirs up to a third of this.
const EV_MAX_ENTRIES: u64 = 1_200_000_000;

/// Index 0..169 of a combo's hand class: pairs on the diagonal, suited above
/// (row = higher rank), offsuit below; row 0 = aces.
pub fn class_index(c1: Card, c2: Card) -> usize {
    let (r1, r2) = (
        12 - rank(c1).max(rank(c2)) as usize,
        12 - rank(c1).min(rank(c2)) as usize,
    );
    if r1 == r2 {
        r1 * 13 + r1
    } else if suit(c1) == suit(c2) {
        r1 * 13 + r2
    } else {
        r2 * 13 + r1
    }
}

pub fn class_label(k: usize) -> String {
    let (r, c) = (k / 13, k % 13);
    let ch = |i: usize| RANK_CHARS[12 - i];
    if r == c {
        format!("{}{}", ch(r), ch(r))
    } else if r < c {
        format!("{}{}s", ch(r), ch(c))
    } else {
        format!("{}{}o", ch(c), ch(r))
    }
}

/// Reach of every player and the dealt cards after `path`.
pub fn walk(s: &MwSolver, path: &[PathStep]) -> Result<(u32, [Vec<f32>; NP], Dealt), String> {
    let w = walk_for_view(s, path)?;
    Ok((w.idx, w.reach, w.dealt))
}

pub(super) struct Walk {
    pub(super) idx: u32,
    pub(super) reach: [Vec<f32>; NP],
    pub(super) dealt: Dealt,
    /// At a fold terminal include the winner's last opponent for the
    /// hypothetical give-up. Earlier folds stay out.
    pub(super) ev_live: u8,
}

pub(super) fn walk_for_view(s: &MwSolver, path: &[PathStep]) -> Result<Walk, String> {
    let mut previous_live = 0;
    let spot = &*s.spot;
    let mut reach: [Vec<f32>; NP] = spot.weights.clone();
    let mut dealt = Dealt::default();
    let mut idx = 0u32;
    for (i, step) in path.iter().enumerate() {
        let node = &spot.tree.nodes[idx as usize];
        previous_live = node.live;
        match (node.kind, step) {
            (KIND_ACTION, PathStep::Action { index: a }) => {
                let na = node.num_children as usize;
                if *a >= na {
                    return Err(format!("step {i}: action {a} out of range ({na} actions)"));
                }
                let k = node.player as usize;
                let nh = spot.hands[k].len();
                let sigma = s.average_strategy(idx);
                for j in 0..nh {
                    reach[k][j] *= sigma[a * nh + j];
                }
                idx = spot.tree.child(node, *a);
            }
            (KIND_CHANCE, PathStep::Card { card: cs }) => {
                let c = card_from_str(cs)?;
                let ch = spot.tree.children[node.children_start as usize + c as usize];
                if ch == SENTINEL || dealt.contains(c) {
                    return Err(format!("step {i}: card {cs} cannot be dealt here"));
                }
                let cm = card_mask(c);
                for k in 0..NP {
                    for (j, h) in spot.hands[k].iter().enumerate() {
                        if h.mask & cm != 0 {
                            reach[k][j] = 0.0;
                        }
                    }
                }
                dealt = dealt.push(c);
                idx = ch;
            }
            _ => {
                return Err(format!(
                    "step {i} does not match the node (kind {})",
                    node.kind
                ))
            }
        }
    }
    let node = &spot.tree.nodes[idx as usize];
    let ev_live = if node.kind == KIND_TERM_FOLD {
        previous_live
    } else {
        node.live
    };
    Ok(Walk {
        idx,
        reach,
        dealt,
        ev_live,
    })
}

fn node_type(node: &MwNode) -> String {
    match node.kind {
        KIND_ACTION => "action",
        KIND_CHANCE => "chance",
        KIND_TERM_FOLD => "terminal_fold",
        KIND_TERM_SHOWDOWN => "terminal_showdown",
        _ => "?",
    }
    .to_string()
}

/// The node's actions, labelled like the heads-up solver's.
pub(crate) fn action_views(s: &MwSolver, node_idx: u32) -> Vec<ActionView> {
    let spot = &*s.spot;
    let node = &spot.tree.nodes[node_idx as usize];
    if node.kind != KIND_ACTION {
        return Vec::new();
    }
    let k = node.player as usize;
    let pot: f64 = node.put.iter().map(|&x| x as f64).sum();
    let cfg = &spot.tree.config;
    (0..node.num_children as usize)
        .map(|a| {
            let action = spot.tree.node_actions(node)[a];
            let child = &spot.tree.nodes[spot.tree.child(node, a) as usize];
            // (nodes keep the money in as f32: nearer to all of it is not told)
            let all = spot.tree.root_put() + cfg.stacks[k];
            let all_in = action.is_aggressive() && child.put[k] as f64 >= all * (1.0 - 1e-6);
            ActionView {
                label: action.label(pot, all_in),
                kind: match action {
                    Action::Fold => "fold",
                    Action::Check => "check",
                    Action::Call(_) => "call",
                    Action::Bet(_) => "bet",
                    Action::Raise(_) => "raise",
                }
                .to_string(),
                amount: match action {
                    Action::Call(_) => (child.put[k] - node.put[k]) as f64,
                    Action::Bet(x) | Action::Raise(x) => x,
                    _ => 0.0,
                },
            }
        })
        .collect()
}

/// One HistoryStep per node along the path, plus the current node, along with
/// the browsed node index and dealt cards (structural tree walk only).
pub(super) fn build_history(
    s: &MwSolver,
    path: &[PathStep],
) -> Result<(Vec<HistoryStep>, u32, Dealt), String> {
    let spot = &*s.spot;
    let cfg = &spot.tree.config;
    let stack_of =
        |node: &MwNode, p: usize| cfg.stacks[p] - (node.put[p] as f64 - spot.tree.root_put());
    let pot_of = |node: &MwNode| node.put.iter().map(|&x| x as f64).sum::<f64>();
    let mut history = Vec::with_capacity(path.len() + 1);
    let mut idx = 0u32;
    let mut dealt = Dealt::default();
    for step in path {
        let node = &spot.tree.nodes[idx as usize];
        match (node.kind, step) {
            (KIND_ACTION, PathStep::Action { index }) => {
                if *index >= node.num_children as usize {
                    return Err(format!(
                        "action {index} out of range ({} actions)",
                        node.num_children
                    ));
                }
                history.push(HistoryStep {
                    kind: "action".to_string(),
                    player: Some(node.player),
                    stack: stack_of(node, node.player as usize),
                    pot: pot_of(node),
                    street: node.street,
                    actions: action_views(s, idx),
                    chosen: Some(*index),
                    card: None,
                });
                idx = spot.tree.child(node, *index);
            }
            (KIND_CHANCE, PathStep::Card { card }) => {
                let c = card_from_str(card)?;
                let ch = spot.tree.children[node.children_start as usize + c as usize];
                if ch == SENTINEL || dealt.contains(c) {
                    return Err(format!("card {card} cannot be dealt here"));
                }
                history.push(HistoryStep {
                    kind: "card".to_string(),
                    player: None,
                    stack: 0.0,
                    pot: pot_of(node),
                    street: node.street,
                    actions: Vec::new(),
                    chosen: None,
                    card: Some(card_to_string(c)),
                });
                dealt = dealt.push(c);
                idx = ch;
            }
            _ => return Err("path step does not match node type".to_string()),
        }
    }
    let node = &spot.tree.nodes[idx as usize];
    let actor = node.kind == KIND_ACTION;
    history.push(HistoryStep {
        kind: match node.kind {
            KIND_ACTION => "action",
            KIND_CHANCE => "card",
            _ => "terminal",
        }
        .to_string(),
        player: actor.then_some(node.player),
        stack: if actor {
            stack_of(node, node.player as usize)
        } else {
            0.0
        },
        pot: pot_of(node),
        street: node.street,
        actions: action_views(s, idx),
        chosen: None,
        card: None,
    });
    Ok((history, idx, dealt))
}

pub(super) fn perm_index(spot: &super::game::MwSpot, perm: &[u8; 4]) -> Result<usize, String> {
    spot.suit_perms
        .iter()
        .position(|pm| pm == perm)
        .ok_or_else(|| "suit permutation is not in the spot symmetry group".to_string())
}

/// Which EVs a node view may work out: (the player to act, the others).
/// Below the root street a pass is cheap; on it, one pass per player is a
/// third of an iteration's work each.
pub(crate) fn ev_budget(s: &MwSolver, node: &MwNode) -> (bool, bool) {
    let tree = &s.spot.tree;
    let first_street = node.street == tree.root_street
        || (node.kind == KIND_CHANCE && node.street == tree.root_street + 1);
    let entries: u64 = tree.data_size.iter().sum();
    if !first_street || entries <= EV_MAX_ENTRIES / NP as u64 {
        (true, true)
    } else {
        (entries <= EV_MAX_ENTRIES, false)
    }
}

/// After p folds the other players can still play, and p's cards block
/// different parts of their ranges. Use the already computed fold CFV for
/// each hand. The average and best reply coincide once p is out.
pub(super) fn display_ev<'a>(
    s: &MwSolver,
    node: &MwNode,
    live: u8,
    p: usize,
    mass: &'a [f32],
    actions: &'a [Vec<f32>],
) -> impl Fn(f32, usize) -> Option<f32> + 'a {
    let fold = if s.spot.icm.is_some() && !actions.is_empty() {
        s.spot
            .tree
            .node_actions(node)
            .iter()
            .position(|a| matches!(a, Action::Fold))
            .map(|a| &actions[a])
    } else {
        None
    };
    // Winner-take-all needs neither hypothetical prize calculation.
    let wta = s
        .spot
        .tree
        .config
        .icm
        .as_ref()
        .is_some_and(|x| x.winner_take_all());
    let loss = match (&s.spot.icm, fold) {
        (Some(pay), None) if !wta => pay.given_up(node, live, p),
        _ => -(node.put[p] as f64),
    };
    move |cfv, i| {
        let m = mass[i] as f64;
        (m > 0.0).then(|| match fold {
            Some(f) => ((cfv as f64 - f[i] as f64) / m) as f32,
            None => (cfv as f64 / m - loss) as f32,
        })
    }
}

/// What winning the pot as it lies at a node is worth to each player over giving
/// it up to those still `live`: EQR is a share of this. `None` where that is the
/// pot itself.
pub(super) fn pot_worth(s: &MwSolver, node: &MwNode, live: u8) -> Option<[f64; NP]> {
    let pay = (s.spot.icm.as_ref()).filter(|_| !s.spot.tree.config.chip_ev())?;
    Some(std::array::from_fn(|p| {
        pay.pot_worth(node, live, p, f64::INFINITY)
    }))
}

/// `Prices` at the decision at `path`, as `crate::Solver::prices` has them.
/// Giving the pot up counts each of the others who can win it alike. The bet
/// or raise faced is told where it was the last action.
pub fn prices(s: &MwSolver, path: &[PathStep]) -> Result<Option<Prices>, String> {
    let tree = &s.spot.tree;
    let node = &tree.nodes[walk(s, path)?.0 as usize];
    let Some(pay) = (s.spot.icm.as_ref()).filter(|_| !tree.config.chip_ev()) else {
        return Ok(None);
    };
    if node.kind != KIND_ACTION {
        return Ok(None);
    }
    // from a player who put in more than p there is no more to win than p put
    // in: the rest is not played for with p
    let worth = |node: &MwNode, p: usize| pay.pot_worth(node, node.live, p, node.put[p] as f64);
    let price = |from: &MwNode, to: &MwNode, p: usize| {
        let cost = pay.given_up(from, from.live, p) - pay.given_up(to, to.live, p);
        (to.put[p] > from.put[p]).then(|| [cost, worth(to, p)].map(|x| x as f32))
    };
    let faced = match path.split_last() {
        Some((PathStep::Action { .. }, before)) => {
            let from = &tree.nodes[walk(s, before)?.0 as usize];
            let p = from.player as usize;
            // (a check or a call puts in no more than somebody has)
            let bets = from.put.iter().all(|&x| node.put[p] > x);
            bets.then(|| price(from, node, p)).flatten()
        }
        _ => None,
    };
    let p = node.player as usize;
    let actions = (0..node.num_children as usize)
        .map(|a| price(node, &tree.nodes[tree.child(node, a) as usize], p))
        .collect();
    Ok(Some(Prices {
        pot: worth(node, p) as f32,
        actions,
        faced,
    }))
}

/// Summarize the node reached by `path` for the Browse page: every
/// player's hands with reach, the card-removal mass (`valid`), showdown
/// equity and EV; the player to act also gets the strategy and an EV per
/// action. A folded player has no equity and no EV.
///
/// Reaches, strategies, and EVs are evaluated on the canonical suit-orbit
/// branch and mapped back to the browsed branch's combos, so mirrored runouts
/// read exact f32 node locks (matching `exploit_view`) without u16
/// re-quantization drift and with a single `walk()`.
pub fn node_view(s: &MwSolver, path: &[PathStep]) -> Result<MwNodeView, String> {
    view(s, path, Values::Budget)
}

/// What a node view works out besides the strategy, the reach and `valid`: the
/// equities and EVs, which take nearly all of its time.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Values {
    Nothing,
    /// Every equity, and the EVs that `ev_budget` allows.
    Budget,
    /// Everything, however long it takes.
    All,
    /// Everything of this player and nothing of the others.
    Only(usize),
}

/// `node_view` with the strategy, reach and `valid` only: no equities and no
/// EVs, which take nearly all of the time.
pub fn strategy_view(s: &MwSolver, path: &[PathStep]) -> Result<MwNodeView, String> {
    view(s, path, Values::Nothing)
}

pub(crate) fn view(s: &MwSolver, path: &[PathStep], values: Values) -> Result<MwNodeView, String> {
    let spot = &*s.spot;
    let (history, browsed_idx, browsed_dealt) = build_history(s, path)?;
    let (canon, perm) = s.canonical_path_with_perm(path);
    let Walk {
        idx,
        reach,
        dealt,
        ev_live,
    } = walk_for_view(s, &canon)?;
    let perm_k = perm_index(spot, &perm)?;
    let node = &spot.tree.nodes[idx as usize];
    let browsed_node = &spot.tree.nodes[browsed_idx as usize];
    let mut board: Vec<String> = spot.board.iter().map(|&c| card_to_string(c)).collect();
    board.extend(browsed_dealt.as_slice().iter().map(|&c| card_to_string(c)));
    let put = node.put.map(|x| x as f64);
    let rr = [&reach[0][..], &reach[1][..], &reach[2][..]];
    let (ev_actor, ev_others) = match values {
        Values::Nothing => (false, false),
        Values::Budget => ev_budget(s, node),
        Values::All | Values::Only(_) => (true, true),
    };
    let actor = (node.kind == KIND_ACTION).then_some(node.player as usize);
    let na = node.num_children as usize;

    let available_cards = (browsed_node.kind == KIND_CHANCE).then(|| {
        (0..52u8)
            .filter(|&c| {
                spot.tree.children[browsed_node.children_start as usize + c as usize] != SENTINEL
                    && !browsed_dealt.contains(c)
            })
            .map(card_to_string)
            .collect::<Vec<_>>()
    });

    let dealt_mask = dealt.as_slice().iter().fold(0u64, |m, &c| m | (1u64 << c));
    let mut skipped_actor = false;
    let mut skipped_others = false;
    let players: [PlayerView; NP] = std::array::from_fn(|p| {
        let nh = spot.hands[p].len();
        let tbl = &spot.hand_perm[p][perm_k];
        let live = node.live & (1 << p) != 0;
        let mut mass = vec![0f32; nh];
        compatible_mass(spot, p, rr, &mut mass);
        for (m, h) in mass.iter_mut().zip(&spot.hands[p]) {
            if h.mask & dealt_mask != 0 {
                *m = 0.0;
            }
        }
        let asked = match values {
            Values::Nothing => false,
            Values::Budget | Values::All => true,
            Values::Only(q) => q == p,
        };
        let eq = if asked {
            showdown_equity(spot, node.live, dealt.as_slice(), p, rr, &mass)
        } else {
            vec![f32::NAN; nh]
        };
        let mut ev: Vec<Option<f32>> = vec![None; nh];
        let mut evs: Option<Vec<Vec<Option<f32>>>> = None;
        let mut sigma: Option<Vec<f32>> = None;
        if actor == Some(p) {
            let sg = s.average_strategy(idx);
            if asked && ev_actor {
                let mut per = vec![vec![None; na]; nh];
                let mut total = vec![0f64; nh];
                let values: Vec<_> = (0..na)
                    .map(|a| s.node_values(spot.tree.child(node, a), p, rr, dealt, false))
                    .collect();
                let ev_of = display_ev(s, node, ev_live, p, &mass, &values);
                for (a, cfv) in values.iter().enumerate() {
                    for i in 0..nh {
                        if let Some(e) = ev_of(cfv[i], i) {
                            per[i][a] = Some(e);
                            total[i] += sg[a * nh + i] as f64 * e as f64;
                        }
                    }
                }
                for i in 0..nh {
                    ev[i] = (mass[i] > 0.0).then_some(total[i] as f32);
                }
                evs = Some(per);
            } else {
                skipped_actor = true;
            }
            sigma = Some(sg);
        } else if live {
            let over = matches!(node.kind, KIND_TERM_FOLD | KIND_TERM_SHOWDOWN);
            if asked && (ev_others || over) {
                let cfv = s.node_values(idx, p, rr, dealt, false);
                let ev_of = display_ev(s, node, ev_live, p, &mass, &[]);
                for i in 0..nh {
                    ev[i] = ev_of(cfv[i], i);
                }
            } else {
                skipped_others = true;
            }
        }
        let hands = (0..nh)
            .map(|i| {
                let h = &spot.hands[p][i];
                let j = tbl[i] as usize;
                HandView {
                    combo: combo_to_string(h.c1, h.c2),
                    c1: h.c1,
                    c2: h.c2,
                    weight: h.weight,
                    reach: reach[p][j],
                    valid: mass[j],
                    eq: (!eq[j].is_nan()).then_some(eq[j]),
                    ev: ev[j],
                    strategy: sigma
                        .as_ref()
                        .map(|sg| (0..na).map(|a| sg[a * nh + j]).collect()),
                    evs: evs.as_ref().map(|e| e[j].clone()),
                }
            })
            .collect();
        PlayerView { hands }
    });

    Ok(MwNodeView {
        node_type: node_type(node),
        street: node.street,
        board,
        pot: put.iter().sum(),
        worth: pot_worth(s, node, ev_live),
        put,
        live: std::array::from_fn(|k| node.live & (1 << k) != 0),
        player: actor.map(|k| k as u8),
        actions: action_views(s, idx),
        next: (actor.is_some().then_some(0..na).into_iter().flatten())
            .map(|a| node_type(&spot.tree.nodes[spot.tree.child(node, a) as usize]))
            .collect(),
        available_cards,
        players,
        locked: s.locks.contains_key(&idx),
        history,
        ev_skipped: if skipped_actor {
            Some("all")
        } else if skipped_others {
            Some("others")
        } else {
            None
        },
    })
}

/// Best response of player `p` from the node reached by `path`, against
/// the other two players' solved strategies (locks included): what each of
/// p's hands makes by playing perfectly from here on, next to what the solved
/// strategy makes. The path is canonicalized and per-hand results mapped back
/// through the suit permutation so mirrored runouts honor locks and report
/// the browsed branch's own combos. Same shape as the heads-up `ExploitView`.
pub fn exploit_view(s: &MwSolver, path: &[PathStep], p: usize) -> Result<ExploitView, String> {
    if p >= NP {
        return Err("exploiter must be 0, 1 or 2".to_string());
    }
    let spot = &*s.spot;
    let (canon, perm) = s.canonical_path_with_perm(path);
    let Walk {
        idx,
        reach,
        dealt,
        ev_live,
    } = walk_for_view(s, &canon)?;
    let node = &spot.tree.nodes[idx as usize];
    let (ev_actor, ev_others) = ev_budget(s, node);
    if !(ev_actor && ev_others) {
        return Err(
            "this spot is too big to work out the best response here; pick a later street"
                .to_string(),
        );
    }
    let nh = spot.hands[p].len();
    let rr = [&reach[0][..], &reach[1][..], &reach[2][..]];
    let dealt_mask = dealt.as_slice().iter().fold(0u64, |m, &c| m | (1u64 << c));
    let mut mass = vec![0f32; nh];
    compatible_mass(spot, p, rr, &mut mass);
    for (m, h) in mass.iter_mut().zip(&spot.hands[p]) {
        if h.mask & dealt_mask != 0 {
            *m = 0.0;
        }
    }
    let k = perm_index(spot, &perm)?;
    let tbl = &spot.hand_perm[p][k];

    let is_actor = node.kind == KIND_ACTION && node.player as usize == p;
    let na = if node.kind == KIND_ACTION {
        node.num_children as usize
    } else {
        0
    };
    let lock = s.locks.get(&idx);

    let mut acfv: Vec<Vec<f32>> = Vec::new();
    let [br_cfv, cur_cfv] = if is_actor {
        let mut cur = vec![0f32; nh];
        for (a, play) in s.average_strategy(idx).chunks_exact(nh).enumerate() {
            let [best, solved] = s.best_and_solved_values(spot.tree.child(node, a), p, rr, dealt);
            let sums = cur.iter_mut().zip(play).zip(solved);
            sums.for_each(|((x, s), v)| *x += s * v);
            acfv.push(best);
        }
        let br = (0..nh)
            .map(|i| match lock {
                Some(l) => (0..na).map(|a| l[a * nh + i] * acfv[a][i]).sum(),
                None => (0..na)
                    .map(|a| acfv[a][i])
                    .fold(f32::NEG_INFINITY, f32::max),
            })
            .collect();
        [br, cur]
    } else {
        s.best_and_solved_values(idx, p, rr, dealt)
    };
    let ev_of = display_ev(s, node, ev_live, p, &mass, &acfv);

    let hands: Vec<ExploitHandView> = (0..nh)
        .map(|i| {
            let h = &spot.hands[p][i];
            let j = tbl[i] as usize;
            let br_ev = ev_of(br_cfv[j], j);
            let cur_ev = ev_of(cur_cfv[j], j);
            let (br_strategy, evs) = if is_actor {
                let strat: Vec<f32> = match lock {
                    Some(l) => (0..na).map(|a| l[a * nh + j]).collect(),
                    None => {
                        // Compare normalized EVs (chips) when mass > 0 so tiny
                        // opponent reaches cannot collapse large EV gaps below
                        // the tie threshold.
                        let norm = |a: usize| -> f64 {
                            if mass[j] > 0.0 {
                                acfv[a][j] as f64 / mass[j] as f64
                            } else {
                                acfv[a][j] as f64
                            }
                        };
                        let m = (0..na).map(norm).fold(f64::NEG_INFINITY, f64::max);
                        let eps = (m.abs() * 1e-5).max(1e-5);
                        let win: Vec<bool> = (0..na).map(|a| m - norm(a) <= eps).collect();
                        let w = win.iter().filter(|&&x| x).count().max(1) as f32;
                        (0..na)
                            .map(|a| if win[a] { 1.0 / w } else { 0.0 })
                            .collect()
                    }
                };
                (
                    Some(strat),
                    Some((0..na).map(|a| ev_of(acfv[a][j], j)).collect()),
                )
            } else {
                (None, None)
            };
            ExploitHandView {
                combo: combo_to_string(h.c1, h.c2),
                c1: h.c1,
                c2: h.c2,
                weight: h.weight,
                reach: reach[p][j],
                valid: mass[j],
                br_ev,
                cur_ev,
                gain: br_ev.zip(cur_ev).map(|(b, c)| b - c),
                br_strategy,
                evs,
            }
        })
        .collect();

    // Range averages weight by reach x valid, like every other range EV.
    let mut wsum = 0f64;
    let (mut b, mut c) = (0f64, 0f64);
    for h in &hands {
        if let (Some(be), Some(ce)) = (h.br_ev, h.cur_ev) {
            let w = h.reach as f64 * h.valid as f64;
            if w > 0.0 {
                wsum += w;
                b += w * be as f64;
                c += w * ce as f64;
            }
        }
    }
    let avg = |x: f64| (wsum > 1e-12).then(|| (x / wsum) as f32);
    Ok(ExploitView {
        node_type: node_type(node),
        exploiter: p as u8,
        player: (node.kind == KIND_ACTION).then_some(node.player),
        actions: action_views(s, idx),
        locked: lock.is_some(),
        hands,
        avg_br_ev: avg(b),
        avg_cur_ev: avg(c),
        avg_gain: avg(b - c),
    })
}
