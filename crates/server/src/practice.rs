//! Practice: hands dealt from the solves that are open, played one decision
//! at a time, and what came of the rounds.
//!
//! - `deal`: a hand from the postflop solve open in Browse, or on the next flop
//!   of a round that has a new one every hand (`practice_flops.rs`), played by
//!   the solve to the user's first decision. The reply carries that decision as
//!   My Hands keeps one (`hands.rs`): the actions, how often the range and the
//!   user's cards take each, what each is worth to the cards. The page grades
//!   the answer with it at once.
//! - `act`: the user's answer; the solve plays the other seat and the next
//!   cards up to the user's next decision or the end of the hand.
//! - `why`: the splits behind an answer, which take a moment: the page asks
//!   for them while the grade is already on the screen.
//! - `preflop`: one decision before the flop from the game open in the
//!   Preflop Lab.
//! - `lines`: the lines of that game on which two players see a flop, for
//!   hands on a new flop each.
//! - `rounds` / `keep_round`: the last rounds, one small file, so the desk and
//!   the phone show the same list.
//!
//! The hand lives in the page: every request brings the steps so far. The
//! solves are only read, never changed.

use solver::{
    cards::{card_mask, cards_to_string, combo_to_string, parse_cards},
    datagen::Rng,
    deal::{Dealt, Stand},
    evaluator::{category_name, evaluate7},
    preflop::deal::PfSpot,
    query::NodeView,
    reasons::PLAYED,
};

use super::practice_flops::{Flop, Turn};
use super::*;

/// Rounds kept, newest last.
const ROUNDS: usize = 200;
/// Lines of the game before the flop that are offered: those at least this
/// share of the hands take, and no more than so many.
const LINE_SHARE: f64 = 0.0015;
const LINES: usize = 24;

type Cards = (u8, u8);

/// A new random start for each deal: the clock, stirred by a counter so two
/// deals of one moment differ.
pub(crate) fn fresh_rng() -> Rng {
    static DEALS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1);
    let n = DEALS.fetch_add(1, Ordering::Relaxed);
    Rng::new(nanos ^ n.wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

pub(crate) fn two_cards(text: &str) -> Result<Cards, String> {
    match parse_cards(text)?.as_slice() {
        [a, b] if a != b => Ok((*a, *b)),
        _ => Err(format!("{text} is not two cards")),
    }
}

/// A card is in one place only: in one hand, or on the board.
pub(crate) fn no_card_twice(hands: &[Cards], board: &[u8], dealt: &[u8]) -> Result<(), String> {
    let mut held = 0;
    for card in hands.iter().flat_map(|h| [h.0, h.1]) {
        if held & card_mask(card) != 0 {
            return Err("two hands share a card".into());
        }
        held |= card_mask(card);
    }
    let mut out = board.iter().chain(dealt);
    if out.any(|&card| held & card_mask(card) != 0) {
        return Err("a hand shares a card with the board".into());
    }
    Ok(())
}

/// When GTOpen was started, for names: a page left open knows some from before.
pub(crate) fn started() -> u128 {
    static STARTED: std::sync::LazyLock<u128> = std::sync::LazyLock::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis())
    });
    *STARTED
}

/// What a hand of a solve that is no longer open is told.
pub(crate) const MOVED: &str = "Another spot was opened since then.";

pub(crate) fn solve_name(generation: u64) -> String {
    format!("{:x}-{generation}", started())
}

/// The open postflop solve and a name for it that no other solve ever has: a
/// hand, and a decision Browse shows, belong to it.
pub(crate) fn named_solve(state: &AppState) -> Result<(Arc<Mutex<Solver>>, String), ApiError> {
    let session = lock_unpoisoned(&state.session);
    let open = session
        .as_ref()
        .ok_or_else(|| bad_request("no spot built yet"))?;
    let name = solve_name(state.opened.load(Ordering::Relaxed));
    Ok((open.solver.clone(), name))
}

/// The solve a hand was dealt from: a flop of the round that is played, or the
/// open one, which has to be at rest. Without a name the open one is meant.
fn solve_of(state: &AppState, name: Option<String>) -> Result<Flop, ApiError> {
    if let Some(flop) = name.as_deref().and_then(|n| state.flops.find(n)) {
        return flop;
    }
    at_rest(state)?;
    let (solver, open) = named_solve(state)?;
    if name.is_some_and(|n| n != open) {
        return Err(bad_request(MOVED));
    }
    Ok(Flop::opened(open, solver))
}

fn at_rest(state: &AppState) -> Result<(), ApiError> {
    if !lock_unpoisoned(&state.status).busy() {
        return Ok(());
    }
    let why = "A solve is running. Practice can deal from it when it has stopped.";
    Err((StatusCode::CONFLICT, why.into()))
}

/// Run `f` with a solve locked, off the async threads.
async fn with_solve<T: Send + 'static>(
    state: &Arc<AppState>,
    solve: Flop,
    f: impl FnOnce(&mut Solver, &Flop) -> Result<T, String> + Send + 'static,
) -> Result<T, ApiError> {
    let app = state.clone();
    tokio::task::spawn_blocking(move || {
        let mut s = browse_lock(&solve.solver);
        if solve.open {
            at_rest(&app)?;
        }
        if s.iteration == 0 {
            return Err(bad_request("The open spot is not solved yet."));
        }
        s.ensure_symmetric();
        f(&mut s, &solve).map_err(bad_request)
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
}

/// A decision as the solve plays it, and what each action is worth to every
/// hand of the player who decides.
pub(crate) struct Look {
    view: NodeView,
    worth: Vec<Option<Vec<Option<f32>>>>,
}

/// Look at the decision at `path`, where `seat` acts. On the flop that reads
/// the whole solve, seconds for a big one, so a flop of a round keeps what it
/// has seen of its flop decisions: many hands come to the same few.
pub(crate) fn look(
    s: &Solver,
    flop: &Flop,
    path: &[PathStep],
    seat: usize,
) -> Result<Arc<Look>, String> {
    let key = format!("{seat} {path:?}");
    // (one that is open in Browse can be locked and solved on)
    if !flop.open {
        if let Some(seen) = lock_unpoisoned(&flop.seen).get(&key) {
            return Ok(seen.clone());
        }
    }
    let worth = s.exploit_view(path, seat)?.hands.into_iter();
    let look = Arc::new(Look {
        worth: worth.map(|h| h.evs).collect(),
        view: s.node_view(path)?,
    });
    if !flop.open && look.view.street == 0 {
        lock_unpoisoned(&flop.seen).insert(key, look.clone());
    }
    Ok(look)
}

/// The decision at the end of `path` for these cards, with no action chosen
/// yet, in the shape My Hands keeps its decisions in.
fn decision(
    s: &Solver,
    path: &[PathStep],
    view: &NodeView,
    evs: Vec<Option<f32>>,
    who: usize,
    want: Cards,
) -> Result<serde_json::Value, String> {
    let freqs = hands::range_freqs(view);
    let held = view.players[who]
        .hands
        .iter()
        .find(|h| hands::same_combo((h.c1, h.c2), want));
    let folds = hands::folds_of(s, path, view, &freqs, usize::MAX, want);
    // actions nobody acts behind: priced however seldom the range takes them
    let mut line = path.to_vec();
    let ends: Vec<bool> = (0..view.actions.len())
        .map(|index| {
            line.push(PathStep::Action { index });
            let over = s.betting_over(&line).unwrap_or(false);
            line.pop();
            over
        })
        .collect();
    Ok(serde_json::json!({
        "street": view.street,
        "board": view.board,
        "pot": view.pot,
        "actions": view.actions,
        "freqs": freqs,
        "mine": held.and_then(|h| h.strategy.clone()),
        "held": held.map_or(0.0, |h| if h.weight > 0.0 { (h.reach / h.weight) as f64 } else { 0.0 }),
        "evs": evs,
        "eq": held.and_then(|h| h.eq),
        "folds": folds,
        "prices": s.prices(path)?,
        "ends": ends,
        "path": path,
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct DealRequest {
    /// The user's seat: 0 first to act after the flop, 1 last; none: either.
    #[serde(default)]
    seat: Option<usize>,
    /// The street of the user's first decision: 0 flop, 1 turn, 2 river.
    #[serde(default)]
    street: u8,
    /// Only cards for which the two best actions are worth about the same.
    #[serde(default)]
    close: bool,
    /// Deal to this decision and no other, for the player who acts there
    /// (Browse's DRILL HERE); `seat` and `street` then do not count.
    #[serde(default)]
    path: Option<Vec<PathStep>>,
    /// The solve `path` was read from (`solve` of `/api/node`): it means
    /// something else in another one.
    #[serde(default)]
    solve: Option<String>,
    /// A round with a new flop every hand: deal on its next one.
    #[serde(default)]
    round: Option<String>,
}

pub(crate) async fn deal(
    State(state): State<Arc<AppState>>,
    Json(req): Json<DealRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (solve, next) = match req.round.clone() {
        Some(round) => {
            let seats: &[usize] = match req.seat {
                _ if req.street > 0 => &[],
                Some(0) => &[0],
                Some(_) => &[1],
                None => &[0, 1],
            };
            match state.flops.turn(&round, seats)? {
                Turn::Wait(first) => return Ok(Json(serde_json::json!({ "wait": first }))),
                Turn::Deal { flop, next } => (flop, next),
            }
        }
        None => (solve_of(&state, req.solve.clone())?, None),
    };
    let out = with_solve(&state, solve, move |s, flop| {
        if req.street > 2 || req.seat.is_some_and(|p| p > 1) {
            return Err("no such seat or street".into());
        }
        let mut rng = fresh_rng();
        let mut d = match &req.path {
            Some(path) => s.deal_at(path, &mut rng)?,
            None => {
                // either seat: not the one that plays a player model
                let any = rng.below(2) as usize;
                let seat = req
                    .seat
                    .unwrap_or_else(|| if s.plays_a_model(any) { 1 - any } else { any });
                // a spot that begins on the turn or river has no earlier street
                let street = req.street.max(s.spot.tree.nodes[0].street);
                s.deal_hand(seat, street, &mut rng)?
            }
        };
        let seat = d.hero;
        let look = look(s, flop, &d.path, seat)?;
        let view = &look.view;
        if req.close {
            let freqs = hands::range_freqs(view);
            s.deal_close(&mut d, view, &look.worth, &freqs, &mut rng);
        }
        let evs = evs_of(&look, &d);
        Ok(serde_json::json!({
            // the hand goes on only in this solve (`solve_of`): its steps mean
            // something else in another one
            "solve": flop.name,
            // the hand is on the same flop as the last one: how far the next is
            "next": next,
            "hero": d.hero,
            "cards": [combo_to_string(d.cards[0].0, d.cards[0].1), combo_to_string(d.cards[1].0, d.cards[1].1)],
            "positions": s.positions,
            "stack": s.spot.config.tree.effective_stack,
            "start": s.spot.config.tree.starting_pot,
            "path": d.path,
            "history": view.history,
            "decision": decision(s, &d.path, view, evs, d.hero, d.cards[d.hero])?,
        }))
    })
    .await?;
    Ok(Json(out))
}

/// The value of each action to the dealt cards.
fn evs_of(look: &Look, d: &Dealt) -> Vec<Option<f32>> {
    look.view.players[d.hero]
        .hands
        .iter()
        .position(|h| hands::same_combo((h.c1, h.c2), d.cards[d.hero]))
        .and_then(|i| look.worth.get(i).cloned().flatten())
        .unwrap_or_default()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ActRequest {
    /// The solve the hand was dealt from (`solve` in the deal).
    solve: String,
    path: Vec<PathStep>,
    hero: usize,
    /// Both players' cards, first to act first.
    cards: [String; 2],
    chosen: usize,
}

pub(crate) async fn act(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ActRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let solve = solve_of(&state, Some(req.solve))?;
    let out = with_solve(&state, solve, move |s, flop| {
        let cards = [two_cards(&req.cards[0])?, two_cards(&req.cards[1])?];
        if req.hero > 1 {
            return Err("no such seat".into());
        }
        let dealt = s.walk_path(&req.path)?.dealt;
        let dealt = &dealt.cards[..dealt.len as usize];
        no_card_twice(&cards, &s.spot.board, dealt)?;
        let (actions, shares) = s.action_shares(&req.path, &[])?;
        if req.chosen >= actions.len() {
            return Err("no such action".into());
        }
        let mut path = req.path;
        path.push(PathStep::Action { index: req.chosen });
        // nobody was trained on the line behind an action the range hardly
        // takes: the hand ends with the answer
        if shares[req.chosen] < PLAYED as f64 && !s.betting_over(&path)? {
            return Ok(serde_json::json!({
                "path": path, "history": s.path_history(&path)?, "end": {"kind": "off"},
            }));
        }
        let stand = s.play_on(&mut path, cards, req.hero, 0, &mut fresh_rng())?;
        if stand == Stand::Turn {
            let look = look(s, flop, &path, req.hero)?;
            let view = &look.view;
            let d = Dealt { cards, hero: req.hero, path };
            let evs = evs_of(&look, &d);
            return Ok(serde_json::json!({
                "path": d.path,
                "history": view.history,
                "decision": decision(s, &d.path, view, evs, d.hero, cards[d.hero])?,
            }));
        }
        let walk = s.walk_path(&path)?;
        let node = &s.spot.tree.nodes[walk.node_idx as usize];
        let mut board = s.spot.board.clone();
        board.extend_from_slice(&walk.dealt.cards[..walk.dealt.len as usize]);
        let end = match stand {
            Stand::Fold(who) => serde_json::json!({"kind": "fold", "who": who, "winner": 1 - who}),
            _ => {
                let rank = |c: Cards| {
                    let mut all = board.clone();
                    all.extend([c.0, c.1]);
                    evaluate7(&all)
                };
                let ranks = [rank(cards[0]), rank(cards[1])];
                let winner = match ranks[0].cmp(&ranks[1]) {
                    std::cmp::Ordering::Greater => Some(0),
                    std::cmp::Ordering::Less => Some(1),
                    std::cmp::Ordering::Equal => None,
                };
                serde_json::json!({
                    "kind": "showdown", "winner": winner,
                    "ranks": [category_name(ranks[0]), category_name(ranks[1])],
                })
            }
        };
        Ok(serde_json::json!({
            "path": path,
            "history": s.path_history(&path)?,
            "board": board.iter().map(|&c| cards_to_string(&[c])).collect::<Vec<_>>(),
            "put": node.put,
            // what the house takes: the winner's gain is that much short of
            // what the other player put in
            "rake": if s.spot.config.tree.icm.is_some() { 0.0 } else { (node.put[0].min(node.put[1]) - node.t_win).max(0.0) },
            "end": end,
        }))
    })
    .await?;
    Ok(Json(out))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WhyRequest {
    pub(crate) solve: String,
    pub(crate) path: Vec<PathStep>,
    pub(crate) cards: String,
    pub(crate) chosen: usize,
}

/// WHY for an answer: the chosen action against every other solved choice.
pub(crate) async fn why(
    State(state): State<Arc<AppState>>,
    Json(req): Json<WhyRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let solve = solve_of(&state, Some(req.solve))?;
    let out = with_solve(&state, solve, move |s, flop| {
        let want = two_cards(&req.cards)?;
        let node = s.walk_path(&req.path)?.node_idx as usize;
        let seat = s.spot.tree.nodes[node].player.min(1);
        let look = look(s, flop, &req.path, seat as usize)?;
        let view = &look.view;
        let who = view.player.ok_or("nobody acts there")? as usize;
        if req.chosen >= view.actions.len() {
            return Err("no such action".into());
        }
        Ok(hands::answer_whys(
            s, &req.path, view, who, want, req.chosen,
        ))
    })
    .await?;
    Ok(Json(out))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct PfRequest {
    /// The user's seat in the game's order; none: any seat that is solved.
    #[serde(default)]
    seat: Option<usize>,
    spot: PfSpot,
    #[serde(default)]
    close: bool,
}

pub(crate) async fn preflop(
    State(state): State<Arc<AppState>>,
    Json(req): Json<PfRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (solver, _, status) = pf_session(&state)?;
    let running_err = || {
        (
            StatusCode::CONFLICT,
            "The Preflop Lab is solving. Practice can deal from it when it has stopped.".into(),
        )
    };
    if lock_unpoisoned(&status).state == "running" {
        return Err(running_err());
    }
    tokio::task::spawn_blocking(move || {
        if lock_unpoisoned(&status).state == "running" {
            return Err(running_err());
        }
        let s = pf_solver_lock(&solver);
        if lock_unpoisoned(&status).state == "running" {
            return Err(running_err());
        }
        if s.iteration == 0 {
            return Err(bad_request(
                "The game in the Preflop Lab is not solved yet.",
            ));
        }
        let d = s
            .deal_decision(req.seat, req.spot, req.close, &mut fresh_rng())
            .map_err(bad_request)?;
        let view = s.node_view(&d.path).map_err(bad_request)?;
        let class = solver::preflop::deal::class_of(d.cards);
        let na = view.actions.len();
        let row = |v: &[Option<f32>]| (0..na).map(|a| v[a * 169 + class]).collect::<Vec<_>>();
        let mine = view
            .strategy
            .as_ref()
            .map(|st| (0..na).map(|a| st[a * 169 + class]).collect::<Vec<_>>());
        Ok(Json(serde_json::json!({
            "seat": d.seat,
            "cards": combo_to_string(d.cards.0, d.cards.1),
            "config": s.cfg,
            "history": view.history,
            "decision": {
                "street": "pre",
                "pos": view.actor_pos,
                "pot": view.pot,
                "actions": view.actions.iter()
                    .map(|a| serde_json::json!({"label": a.label, "kind": a.kind, "to": a.to}))
                    .collect::<Vec<_>>(),
                "freqs": view.actions.iter().map(|a| a.freq).collect::<Vec<_>>(),
                "mine": mine,
                "held": view.reach.as_ref().map_or(1.0, |r| r[class]),
                "evs": row(&d.evs),
                "path": d.path,
            },
        })))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
}

/// The two-player flops of the game in the Preflop Lab, most common first.
pub(crate) async fn lines(
    State(state): State<Arc<AppState>>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let (solver, _, status) = pf_session(&state)?;
    tokio::task::spawn_blocking(move || {
        let s = pf_solver_lock(&solver);
        let publication = {
            let st = lock_unpoisoned(&status);
            st.check_idle(None)?;
            st.publication()
        };
        let mut lines = s.flop_lines(LINE_SHARE);
        lines.truncate(LINES);
        Ok(Json(serde_json::json!({
            "lines": lines, "config": s.cfg, "publication": publication,
        })))
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?
}

// ------------------------------------------------------------- the rounds --

fn rounds_path() -> std::path::PathBuf {
    std::path::PathBuf::from("saves/practice.json")
}

fn read_rounds(path: &std::path::Path) -> Vec<serde_json::Value> {
    hands::read_json(path)
        .and_then(|v| v["rounds"].as_array().cloned())
        .unwrap_or_default()
}

/// `rounds` with this one added, the oldest dropped over `ROUNDS`. A round
/// sent again (same `id`, played on or finished later) takes its old place.
fn add_round(rounds: &mut Vec<serde_json::Value>, round: serde_json::Value) {
    match rounds.iter_mut().find(|r| r["id"] == round["id"]) {
        Some(old) => *old = round,
        None => rounds.push(round),
    }
    let over = rounds.len().saturating_sub(ROUNDS);
    rounds.drain(..over);
}

pub(crate) async fn rounds() -> Json<serde_json::Value> {
    Json(serde_json::json!({ "rounds": read_rounds(&rounds_path()) }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct RoundRequest {
    round: serde_json::Value,
}

pub(crate) async fn keep_round(
    Json(req): Json<RoundRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    static WRITING: Mutex<()> = Mutex::new(());
    if !req.round["id"].is_string() {
        return Err(bad_request("a round needs an id"));
    }
    let _one = lock_unpoisoned(&WRITING);
    let path = rounds_path();
    std::fs::create_dir_all("saves").map_err(|e| bad_request(e.to_string()))?;
    let mut rounds = read_rounds(&path);
    add_round(&mut rounds, req.round);
    hands::write_atomic(&path, &serde_json::json!({ "rounds": rounds })).map_err(bad_request)?;
    Ok(Json(serde_json::json!({ "rounds": rounds })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_keep_the_newest_and_replace_by_id() {
        let mut rounds = Vec::new();
        for i in 0..ROUNDS + 5 {
            add_round(
                &mut rounds,
                serde_json::json!({"id": i.to_string(), "n": 1}),
            );
        }
        assert_eq!(rounds.len(), ROUNDS);
        assert_eq!(rounds[0]["id"], "5");
        add_round(&mut rounds, serde_json::json!({"id": "7", "n": 2}));
        assert_eq!(rounds.len(), ROUNDS);
        assert_eq!(rounds[2]["n"], 2);
    }

    #[test]
    fn cards_are_read_as_two() {
        assert!(two_cards("AhKd").is_ok());
        assert!(two_cards("AhAh").is_err());
        assert!(two_cards("Ah").is_err());
    }

    /// Opens a small solve on `board`, and deals a hand from it: its name.
    async fn open_and_deal(state: &Arc<AppState>, board: &str) -> String {
        let bets = r#"[{}, {"bet": [{"PotPct": 50.0}]}, {"bet": [{"PotPct": 50.0}]}]"#;
        let config: SpotConfig = serde_json::from_str(&format!(
            r#"{{
                "board": "{board}",
                "range_oop": "AA,KK,QQ,JJ",
                "range_ip": "AA,KK,QQ,JJ",
                "tree": {{
                    "starting_pot": 20.0,
                    "effective_stack": 40.0,
                    "oop": {bets},
                    "ip": {bets}
                }}
            }}"#
        ))
        .unwrap();
        let mut s = Solver::new(Arc::new(Spot::new(config).unwrap()));
        for _ in 0..5 {
            s.iterate();
        }
        install_session(
            state,
            Session {
                solver: Arc::new(Mutex::new(s)),
                stop: Arc::new(AtomicBool::new(false)),
                worker: None,
                lock_gen: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            },
            StatusInfo {
                state: "done".into(),
                ..Default::default()
            },
        );
        let any = serde_json::from_value(serde_json::json!({})).unwrap();
        let Json(dealt) = deal(State(state.clone()), Json(any)).await.unwrap();
        dealt["solve"].as_str().unwrap().to_string()
    }

    /// A solve used to be named by its place in memory. The next one often
    /// stood there, and the hand went on in a spot it was not dealt from.
    /// With tournament payouts a dealt decision says what its chips are worth,
    /// for the pot odds the page shows before the answer.
    #[tokio::test]
    async fn a_deal_with_payouts_says_what_chips_are_worth() {
        for payouts in [Some([60.0, 40.0]), None] {
            let tree = serde_json::json!({
                "starting_pot": 20.0, "effective_stack": 20.0,
                "ip": [{}, {}, {"bet": [{"PotPct": 100.0}]}],
                "oop": [{}, {}, {"bet": [{"PotPct": 100.0}]}],
                "icm": payouts.map(|p| serde_json::json!({"payouts": p, "others": [30.0]})),
            });
            let config: SpotConfig = serde_json::from_value(serde_json::json!({
                "board": "Ks8s4d2c9h", "range_oop": "AA,JJ", "range_ip": "QQ,TT", "tree": tree,
            }))
            .unwrap();
            let mut s = Solver::new(Arc::new(Spot::new(config).unwrap()));
            for _ in 0..5 {
                s.iterate();
            }
            let state = Arc::new(AppState::default());
            let session = Session {
                solver: Arc::new(Mutex::new(s)),
                stop: Arc::new(AtomicBool::new(false)),
                worker: None,
                lock_gen: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            };
            let done = StatusInfo {
                state: "done".into(),
                ..Default::default()
            };
            install_session(&state, session, done);
            // the second player faces the bet
            let at = serde_json::json!({"path": [{"type": "action", "index": 1}]});
            let at = serde_json::from_value(at).unwrap();
            let Json(dealt) = deal(State(state), Json(at)).await.unwrap();
            let d = &dealt["decision"];
            assert_eq!(d["actions"][1]["kind"], "call", "{d}");
            if payouts.is_none() {
                assert!(d["prices"].is_null(), "{d}");
                continue;
            }
            let share = |v: &serde_json::Value| v[0].as_f64().unwrap() / v[1].as_f64().unwrap();
            assert!(share(&d["prices"]["actions"][1]) > 0.35, "{d}");
            assert!(share(&d["prices"]["faced"]) > 0.52, "{d}");
        }
    }

    #[tokio::test]
    async fn a_hand_ends_when_another_spot_is_opened() {
        let state = Arc::new(AppState::default());
        let mut names = std::collections::HashSet::new();
        for i in 0..40 {
            let board = ["Ks8s4d2c7h", "Qs8s4d2c7h", "Js8s4d2c7h"][i % 3];
            let name = open_and_deal(&state, board).await;
            assert!(names.insert(name), "spot {i} has the name of another one");
        }
        let act_in = |solve: String| {
            let hand = serde_json::json!({
                "solve": solve, "path": [], "hero": 0, "cards": ["AhAs", "QhQd"], "chosen": 0,
            });
            act(
                State(state.clone()),
                Json(serde_json::from_value(hand).unwrap()),
            )
        };
        let open = open_and_deal(&state, "Ks8s4d2c7h").await;
        let Json(went_on) = act_in(open.clone()).await.unwrap();
        assert!(went_on["history"].is_array(), "{went_on}");
        open_and_deal(&state, "Js8s4d2c7h").await;
        let (_, words) = act_in(open).await.unwrap_err();
        assert!(words.contains("Another spot was opened"), "{words}");
    }

    /// Browse goes on showing a spot after another window opened a new one: its
    /// DRILL HERE deals in the solve it was read from, or not at all.
    #[tokio::test]
    async fn a_drill_belongs_to_the_solve_browse_shows() {
        let state = Arc::new(AppState::default());
        open_and_deal(&state, "Ks8s4d2c7h").await;
        let root = serde_json::from_value(serde_json::json!({"path": []})).unwrap();
        let Json(shown) = get_node(State(state.clone()), Json(root)).await.unwrap();
        assert!(shown.drill);
        let drill = |solve: String| {
            let ask = serde_json::json!({"path": [], "solve": solve});
            deal(
                State(state.clone()),
                Json(serde_json::from_value(ask).unwrap()),
            )
        };
        let Json(dealt) = drill(shown.solve.clone()).await.unwrap();
        assert_eq!(dealt["solve"], shown.solve);
        open_and_deal(&state, "Js8s4d2c7h").await;
        let (_, words) = drill(shown.solve).await.unwrap_err();
        assert!(words.contains("Another spot was opened"), "{words}");
    }

    #[tokio::test]
    async fn act_rejects_overlapping_hole_and_board_cards() {
        let state = Arc::new(AppState::default());
        let solve_id = open_and_deal(&state, "Ks8s4d2c").await;

        // Two players share a hole card (As).
        let err = act(
            State(state.clone()),
            Json(ActRequest {
                solve: solve_id.clone(),
                path: vec![],
                hero: 0,
                cards: ["AhAs".into(), "AsAd".into()],
                chosen: 0,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert!(err.1.contains("share a card"), "{}", err.1);

        // Hole card overlaps the root board (Ks).
        let err = act(
            State(state.clone()),
            Json(ActRequest {
                solve: solve_id.clone(),
                path: vec![],
                hero: 0,
                cards: ["KsKh".into(), "QhQd".into()],
                chosen: 0,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert!(err.1.contains("board"), "{}", err.1);

        // Hole card overlaps a dealt river card along `path` (7c).
        let err = act(
            State(state),
            Json(ActRequest {
                solve: solve_id,
                path: vec![
                    PathStep::Action { index: 0 },
                    PathStep::Action { index: 0 },
                    PathStep::Card { card: "7c".into() },
                ],
                hero: 0,
                cards: ["Ah7c".into(), "QhQd".into()],
                chosen: 0,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
        assert!(err.1.contains("board"), "{}", err.1);
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)]
    async fn preflop_returns_conflict_without_blocking_on_locked_solver() {
        let cfg: solver::preflop::PreflopConfig = serde_json::from_value(serde_json::json!({
            "positions": ["SB", "BB"],
            "posts": [0.5, 1.0],
            "stack": 10.0,
            "open_raises": [2.5],
            "raise_mults": [],
            "max_raises": 1,
            "realization": "raw"
        }))
        .unwrap();
        let solver = Arc::new(Mutex::new(
            solver::preflop::PreflopSolver::new(cfg, preflop_equity()).unwrap(),
        ));
        let status = Arc::new(Mutex::new(PreflopStatus {
            state: "running".into(),
            ..Default::default()
        }));
        let state = Arc::new(AppState::default());
        pf_install_session(
            &state,
            PreflopSession {
                solver: solver.clone(),
                stop: Arc::new(AtomicBool::new(false)),
                abandon: Arc::new(AtomicBool::new(false)),
                status,
                worker: None,
            },
            None,
        )
        .await
        .unwrap();

        // Hold the solver lock across the call: preflop() must reject 409
        // before attempting to lock the solver.
        let _held = lock_unpoisoned(&solver);
        let err = preflop(
            State(state),
            Json(PfRequest {
                seat: None,
                spot: PfSpot::Any,
                close: false,
            }),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
    }
}
