//! Which of a report's flops the graphics card cannot hold, said before the
//! report runs.
//!
//! A flop goes to the card whole where that fits, else in smaller numbers or a
//! part at a time (`GpuSolver::new_auto`). Only one that fits in none of these
//! ways goes to the processor, which takes many times longer. What comes after
//! a flop's own solve can need more room, because play is locked in it and that
//! runs whole only: the answer to a player model, and WHY's second solve of a
//! flop where a player bets nearly always.
//!
//! What a flop needs follows from its tree, from how many of its suits are
//! alike and from how many hands it leaves. So one flop of each kind is built
//! and measured, and the others are counted from it. Nothing is solved.
//!
//! A warning about a report that would run on the card is worse than none.
//! Where the count has to leave something out it is too low: the locks of a
//! player model are not in it, as nobody knows how many there are before the
//! flop is solved.
#![cfg_attr(not(feature = "card"), allow(dead_code))]

use std::collections::BTreeMap;

use super::*;

/// What does not fit.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct Short {
    /// Flops in the report.
    flops: usize,
    /// Those whose own solve the card cannot hold.
    over: usize,
    /// Those of the others where it cannot hold what comes after: `step`.
    after: usize,
    /// "model": the answer to the player model. "why": WHY's second solve,
    /// which only some flops get.
    step: &'static str,
    /// What the largest of them needs, and what there is.
    need_gb: f64,
    room_gb: f64,
    /// What `room_gb` is. "others": free now, while other programs hold memory
    /// that would help. "beside": the same with a solve of GTOpen's that is
    /// running. "most": all GTOpen can use of an empty card.
    room: &'static str,
}

/// How many ways of swapping suits leave a board as it is: 1 for a rainbow
/// flop, 2 for a two-tone or a rainbow paired one, 6 for a monotone one. The
/// solver does the same work once for cards that differ by such a swap.
fn suit_swaps(board: &[u8]) -> usize {
    let set = |swap: [u8; 4]| {
        board
            .iter()
            .fold(0u64, |m, &c| m | 1 << (c & !3 | swap[(c & 3) as usize]))
    };
    let same = set([0, 1, 2, 3]);
    let mut n = 0;
    for code in 0..256u32 {
        let swap = [0, 2, 4, 6].map(|shift| (code >> shift & 3) as u8);
        let all = swap.iter().fold(0u8, |m, s| m | 1 << s) == 0b1111;
        n += usize::from(all && set(swap) == same);
    }
    n
}

/// Hands of both players that `board` leaves.
fn hands_on(ranges: &[Range; 2], board: &[u8]) -> usize {
    let hands = |r: &Range| {
        (0..solver::cards::NUM_COMBOS)
            .filter(|&i| {
                let (a, b) = solver::cards::combo_from_index(i);
                r.weights[i] > 0.0 && !board.contains(&a) && !board.contains(&b)
            })
            .count()
    };
    hands(&ranges[0]) + hands(&ranges[1])
}

/// Flops that need the same but for the hands they leave.
#[derive(Clone, Debug, PartialEq)]
struct Kind {
    /// The flop to measure: the one that leaves most, so it needs most.
    board: String,
    /// The hands of every flop of the kind, as a share of that one's.
    hands: Vec<f64>,
}

/// The kinds of flop among `boards`.
fn kinds(boards: &[(String, u32)], ranges: &[Range; 2]) -> Vec<Kind> {
    let mut found: BTreeMap<(usize, usize), Vec<(usize, &str)>> = BTreeMap::new();
    for (board, _) in boards {
        let cards = solver::cards::parse_cards(board).unwrap_or_default();
        let kind = (cards.len(), suit_swaps(&cards));
        let hands = hands_on(ranges, &cards);
        found.entry(kind).or_default().push((hands, board));
    }
    found
        .into_values()
        .filter_map(|flops| {
            let &(most, board) = flops.iter().max_by_key(|f| f.0)?;
            Some(Kind {
                board: board.to_string(),
                hands: flops
                    .iter()
                    .map(|f| f.0 as f64 / most.max(1) as f64)
                    .collect(),
            })
        })
        .collect()
}

/// Memory (MB) a flop of a kind needs, by its hands.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Mb {
    /// The part that goes with the hands: this much on the measured flop.
    hands: f64,
    rest: f64,
}

impl Mb {
    fn on(self, hands: f64) -> f64 {
        self.hands * hands + self.rest
    }

    /// The smaller of the two for the measured flop.
    fn min(self, other: Mb) -> Mb {
        if other.on(1.0) < self.on(1.0) {
            other
        } else {
            self
        }
    }
}

/// What the flops of a kind need on the card.
#[derive(Clone, Copy, Debug)]
struct Need {
    /// Whole, as it is. A flop that fits like that runs like that.
    whole: Mb,
    /// In the way that takes least.
    parts: Mb,
    /// What comes after a solve that ran whole, and after one that did not.
    after: Option<[Mb; 2]>,
}

/// The flops that do not fit.
#[derive(Clone, Copy, Default)]
struct Over {
    own: usize,
    after: usize,
    /// What the largest of them needs (MB): of `own`, else of `after`.
    need_mb: f64,
}

/// The flops that do not fit in `room` (MB).
fn over(kinds: &[Kind], needs: &[Need], room: f64) -> Over {
    let (mut found, mut own_mb, mut after_mb) = (Over::default(), 0f64, 0f64);
    for (kind, need) in kinds.iter().zip(needs) {
        for &hands in &kind.hands {
            let whole = need.whole.on(hands) <= room;
            let own = need.parts.on(hands);
            if !whole && own > room {
                found.own += 1;
                own_mb = own_mb.max(own);
            } else if let Some(after) = need.after {
                let after = after[usize::from(!whole)].on(hands);
                if after > room {
                    found.after += 1;
                    after_mb = after_mb.max(after);
                }
            }
        }
    }
    found.need_mb = if found.own > 0 { own_mb } else { after_mb };
    found
}

/// Who has the card, for a report asked for now.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Holder {
    /// None of GTOpen's own solves.
    Nobody,
    /// A solve that goes on beside the report.
    Solve,
    /// One the report does not meet: another report or a My Hands check, which
    /// it waits for, or a shared solve, which makes room for it.
    Ahead,
}

/// `in_use`: one of the solves that say so has the card (`card.rs`).
fn holder(state: &AppState, in_use: bool) -> Holder {
    if lock_unpoisoned(&state.report).running || state.hands.running() || state.share.on_solver() {
        Holder::Ahead
    } else if in_use || state.why.running() {
        Holder::Solve
    } else {
        Holder::Nobody
    }
}

/// `now_mb`: what a flop may use now. `most_mb`: the same on an empty card.
fn short_of(
    kinds: &[Kind],
    needs: &[Need],
    now_mb: f64,
    most_mb: f64,
    holder: Holder,
    step: &'static str,
) -> Option<Short> {
    let count = |o: &Over| o.own + o.after;
    let (now, ever) = (over(kinds, needs, now_mb), over(kinds, needs, most_mb));
    let (over, room_mb, room) = match holder {
        Holder::Ahead => (ever, most_mb, "most"),
        // it starts at once, and fits
        _ if count(&now) == 0 => return None,
        // an empty card would do better: say what is in the way
        Holder::Nobody if count(&ever) < count(&now) => (now, now_mb, "others"),
        Holder::Solve if count(&ever) < count(&now) => (now, now_mb, "beside"),
        _ => (ever, most_mb, "most"),
    };
    (count(&over) > 0).then(|| Short {
        flops: kinds.iter().map(|k| k.hands.len()).sum(),
        over: over.own,
        after: over.after,
        step,
        // rounded apart: 4.96 of 4.94 GB would read as 5.0 of 4.9
        need_gb: (over.need_mb / 100.0).ceil() / 10.0,
        room_gb: (room_mb / 100.0).floor() / 10.0,
        room,
    })
}

/// The last spot measured. The form asks at every change and once more at RUN
/// REPORT.
#[cfg(feature = "card")]
static LAST: Mutex<Option<(String, Vec<Need>)>> = Mutex::new(None);

/// The spot asked about last: nobody waits for the answer to an earlier one.
#[cfg(feature = "card")]
static ASKED: Mutex<String> = Mutex::new(String::new());

/// What a flop of each kind needs, or `None` when one cannot be built (the
/// report itself then says why) or another report was asked about meanwhile.
#[cfg(feature = "card")]
fn needs_of(req: &ReportRequest, kinds: &[Kind]) -> Option<Vec<Need>> {
    use solver::gpu::{estimate_locked_bytes, estimate_low_memory_bytes, estimate_read_bytes};
    /// What the engine's estimates keep free, whatever the flop.
    const HEADROOM_MB: f64 = 512.0 * 1.048576;

    let mut spot = req.spot.clone();
    spot.positions = None;
    if let Some(spec) = &req.sweep {
        // the smallest size leaves most to bet behind it: the biggest tree
        let size = *solver::size_sweep::normalize_sizes(&spec.sizes).first()?;
        let street = sweep::street_of(&kinds.first()?.board);
        spot = sweep::spot_with_size(&spot, spec.player, street, size).ok()?;
    }
    // the player whose free play the dial keeps beside the model's
    let villain = req.villain.as_ref();
    let read = villain.and_then(|v| v.trust.filter(|&t| t < 1.0).map(|_| v.player));
    let why = req.why && req.sweep.is_none();
    let locked = villain.is_some() || why;
    let factor = report_f32_factor(villain, why, req.sweep.is_some());

    let boards: Vec<&str> = kinds.iter().map(|k| k.board.as_str()).collect();
    let key = serde_json::json!([spot, boards, read, locked, factor]).to_string();
    *lock_unpoisoned(&ASKED) = key.clone();
    let mut last = lock_unpoisoned(&LAST); // one at a time
    if let Some((_, needs)) = last.as_ref().filter(|(k, _)| *k == key) {
        return Some(needs.clone());
    }
    let (cap_mb, policy) = (mem_cap_beside_mb(), batch_storage_policy());
    let mut needs = Vec::new();
    for kind in kinds {
        if *lock_unpoisoned(&ASKED) != key {
            return None;
        }
        spot.board = kind.board.clone();
        let cfg = spot.to_spot_config().ok()?;
        let nodes = node_budget(cap_mb, &cfg, policy.budget_storage());
        let built = Spot::new_with_limit(cfg, Some(nodes)).ok()?;
        // the store the report picks for a flop that fits whole, and for one
        // that does not, decides which ways it has
        let store = |card_mb| policy.choose(&built, cap_mb, factor, card_mb).ok();
        let (whole_store, parts_store) = (store(Some(f64::MAX))?.0, store(None)?.0);
        // a budget (MB) with the engine's headroom in it
        let budget = |bytes: u64| Mb {
            hands: bytes as f64 / 1e6 - HEADROOM_MB,
            rest: HEADROOM_MB,
        };
        let whole = budget(built.vram_estimate_bytes());
        let after = locked.then(|| {
            let anew = |store| budget(estimate_locked_bytes(&built, true, store, read));
            let kept = match read {
                // the copies go into all that a budget leaves free, or the
                // solve starts anew with them
                Some(player) => Mb {
                    hands: estimate_read_bytes(&built, true, whole_store, player) as f64 / 1e6,
                    rest: -(GPU_MARGIN_MB as f64),
                }
                .min(anew(whole_store)),
                // locks alone fit wherever the flop did
                None => whole,
            };
            [kept, anew(parts_store)]
        });
        needs.push(Need {
            whole,
            parts: budget(estimate_low_memory_bytes(&built, true, parts_store)),
            after,
        });
    }
    *last = Some((key, needs.clone()));
    Some(needs)
}

#[cfg(not(feature = "card"))]
fn needs_of(_: &ReportRequest, _: &[Kind]) -> Option<Vec<Need>> {
    None
}

/// `card`: free and total memory (MB), or `None` without a card.
fn short(
    state: &AppState,
    req: &ReportRequest,
    boards: &[(String, u32)],
    card: impl Fn() -> Option<(u64, u64)>,
    in_use: impl Fn() -> bool,
) -> Option<Short> {
    card()?; // every solve is on the processor anyway
    let range = |text: &str| Range::parse(text).ok();
    let ranges = [range(&req.spot.range_oop)?, range(&req.spot.range_ip)?];
    let kinds = kinds(boards, &ranges);
    let needs = needs_of(req, &kinds)?;
    // read last: it is the only part of this that changes by itself
    let holder = holder(state, in_use());
    let (free, total) = card()?;
    // as `gpu_budget`, which each flop goes by when it starts
    let room = |mb: u64| gpu_manual_mb().unwrap_or(mb.saturating_sub(GPU_MARGIN_MB)) as f64;
    let step = match req.villain {
        Some(_) => "model",
        None => "why",
    };
    short_of(&kinds, &needs, room(free), room(total), holder, step)
}

/// `POST /api/reports/card`: the body of a run request (the name may be
/// empty). Replies `{short: null}`, or in `short` what does not fit.
pub(crate) async fn card(
    State(state): State<Arc<AppState>>,
    Json(req): Json<ReportRequest>,
) -> Result<Json<serde_json::Value>, ApiError> {
    report_check_spot(&req)?;
    let boards = report_boards(&req).map_err(bad_request)?;
    let short = tokio::task::spawn_blocking(move || {
        short(&state, &req, &boards, card_mb, crate::card::in_use)
    })
    .await
    .map_err(|e| bad_request(e.to_string()))?;
    Ok(Json(serde_json::json!({ "short": short })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use solver::cards::parse_cards;

    /// A run request for `flops` flops of a small tree, with `more` in it.
    fn request(flops: usize, more: serde_json::Value) -> ReportRequest {
        let sizes = |flop: &str| {
            serde_json::json!([
                {"bet": flop, "raise": "60", "donk": ""},
                {"bet": "75", "raise": "60", "donk": ""},
                {"bet": "75", "raise": "60", "donk": ""}
            ])
        };
        let mut body = serde_json::json!({
            "name": "", "flops": flops,
            "spot": {
                "board": "AhKs2d",
                "range_oop": "22+,A2s+,K9s+,QTs+,JTs,T9s,98s,ATo+,KJo+,QJo",
                "range_ip": "22+,A2s+,K5s+,Q8s+,J8s+,T8s+,97s+,87s,76s,A8o+,KTo+,QTo+,JTo",
                "starting_pot": 60.0, "effective_stack": 300.0, "max_raises": 1,
                "oop": sizes("33"), "ip": sizes("33"),
            },
        });
        for (key, value) in more.as_object().unwrap() {
            body[key] = value.clone();
        }
        serde_json::from_value(body).unwrap()
    }

    fn villain(trust: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
            "player": 1, "name": "fish", "trust": trust,
            "stats": {
                "cbet": [60.0, 50.0, 40.0], "fold_to_bet": [45.0, 45.0, 50.0],
                "raise_bet": 8.0, "donk": 10.0, "bet_size": "min"
            },
        })
    }

    fn ranges(req: &ReportRequest) -> [Range; 2] {
        [&req.spot.range_oop, &req.spot.range_ip].map(|r| Range::parse(r).unwrap())
    }

    #[test]
    fn a_board_is_counted_by_the_suits_that_are_alike() {
        for (board, swaps) in [
            ("Qh7s2d", 1),
            ("Qh7h2d", 2),
            ("QhQd2s", 2),
            ("QhQd2h", 2),
            ("Qh7h2h", 6),
            ("QhQdQs", 6),
            ("Qh7s2d3c", 1),
            ("Qh7h2d3d", 2),
        ] {
            let cards = parse_cards(board).unwrap();
            assert_eq!(suit_swaps(&cards), swaps, "{board}");
        }
    }

    #[test]
    fn a_kind_is_measured_on_the_flop_that_leaves_most_hands() {
        // both players hold aces and kings only: an ace on the board takes some
        let ranges = ["AA,KK", "AK"].map(|r| Range::parse(r).unwrap());
        let boards = ["Ah7s2d", "Qh7s2d", "AhKs2d", "Qh7h2h"].map(|b| (b.to_string(), 1));
        let found = kinds(&boards, &ranges);
        let all = 6.0 + 6.0 + 16.0;
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].board, "Qh7s2d");
        let hands = [(3.0 + 6.0 + 12.0) / all, 1.0, (3.0 + 3.0 + 9.0) / all];
        assert_eq!(found[0].hands, hands);
        assert_eq!(
            (found[1].board.as_str(), &found[1].hands[..]),
            ("Qh7h2h", &[1.0][..])
        );
    }

    const fn mb(hands: f64) -> Mb {
        Mb { hands, rest: 500.0 }
    }

    /// Ten flops of one kind that leave from 55% to 100% of the hands.
    fn ten() -> [Kind; 1] {
        let hands = (0..10).map(|i| 1.0 - 0.05 * i as f64).collect();
        [Kind {
            board: "Qh7s2d".into(),
            hands,
        }]
    }

    /// `short_of` with nothing else on the card, or as `holder` says.
    fn said(need: Need, now_mb: f64, most_mb: f64, holder: Holder) -> Option<Short> {
        short_of(&ten(), &[need], now_mb, most_mb, holder, "model")
    }

    #[test]
    fn a_flop_is_short_only_where_no_way_fits() {
        // whole 2500 MB for the largest, a part at a time 1500
        let need = Need {
            whole: mb(2000.0),
            parts: mb(1000.0),
            after: None,
        };
        let at = |room| said(need, room, room, Holder::Nobody);
        assert_eq!(at(9000.0), None);
        // not whole, but in parts: it still runs on the card
        assert_eq!(at(1500.0), None);
        let short = at(1449.0).unwrap();
        assert_eq!((short.flops, short.over, short.after), (10, 2, 0));
        assert_eq!((short.need_gb, short.room_gb), (1.5, 1.4));
        assert_eq!(at(600.0).unwrap().over, 10);
        // one megabyte short does not read as "1.5 GB, and there is 1.5"
        let close = at(1499.0).unwrap();
        assert_eq!((close.over, close.need_gb, close.room_gb), (1, 1.5, 1.4));
    }

    #[test]
    fn what_comes_after_a_solve_is_counted_by_how_that_one_ran() {
        let need = Need {
            whole: mb(2000.0),
            parts: mb(1000.0),
            after: Some([mb(3000.0), mb(1500.0)]),
        };
        let at = |room| said(need, room, room, Holder::Nobody);
        let count = |room| at(room).map(|s| (s.over, s.after, s.need_gb));
        // whole, then with its copies beside it
        assert_eq!(count(3500.0), None);
        assert_eq!(count(3300.0), Some((0, 2, 3.5)));
        // none of them ran whole: what comes after is in small numbers too
        assert_eq!(count(1560.0), Some((0, 6, 2.0)));
        // the flop itself comes first, and counts once
        assert_eq!(count(1449.0), Some((2, 6, 1.5)));
    }

    #[test]
    fn the_room_named_is_the_one_that_can_change() {
        let need = Need {
            whole: mb(2000.0),
            parts: mb(1000.0),
            after: None,
        };
        let room = |now, most, holder| said(need, now, most, holder).map(|s| (s.room, s.room_gb));
        // an empty card would hold them: say what is in the way
        assert_eq!(room(1000.0, 8000.0, Holder::Nobody), Some(("others", 1.0)));
        assert_eq!(room(1000.0, 8000.0, Holder::Solve), Some(("beside", 1.0)));
        // it would not
        assert_eq!(room(500.0, 700.0, Holder::Nobody), Some(("most", 0.7)));
        assert_eq!(room(500.0, 700.0, Holder::Solve), Some(("most", 0.7)));
        // some of them
        assert_eq!(room(1000.0, 1400.0, Holder::Nobody), Some(("others", 1.0)));
        // what is on the card now is gone when this report starts
        assert_eq!(room(100.0, 8000.0, Holder::Ahead), None);
        assert_eq!(room(100.0, 700.0, Holder::Ahead), Some(("most", 0.7)));
    }

    /// With more room a flop runs whole in f32, and then its copies may not
    /// fit where small numbers would have.
    #[test]
    fn a_report_that_fits_now_is_not_warned_about() {
        let need = Need {
            whole: mb(2000.0),
            parts: mb(500.0),
            after: Some([mb(4000.0), mb(800.0)]),
        };
        assert_eq!(said(need, 1400.0, 3000.0, Holder::Nobody), None);
        assert_eq!(said(need, 1400.0, 3000.0, Holder::Solve), None);
        let short = said(need, 1400.0, 3000.0, Holder::Ahead).unwrap();
        assert_eq!((short.room, short.after), ("most", 8));
    }

    #[test]
    fn who_has_the_card() {
        let state = AppState::default();
        assert_eq!(holder(&state, false), Holder::Nobody);
        assert_eq!(holder(&state, true), Holder::Solve);
        // gone when the report starts, whatever else is on the card
        state.share.set_test_on_solver(true);
        assert_eq!(holder(&state, true), Holder::Ahead);
        state.share.set_test_on_solver(false);
        state.hands.set_running_for_test(true);
        assert_eq!(holder(&state, true), Holder::Ahead);
        state.hands.set_running_for_test(false);
        lock_unpoisoned(&state.report).running = true;
        assert_eq!(holder(&state, true), Holder::Ahead);
    }

    #[tokio::test]
    async fn a_request_is_answered_or_refused_like_a_run() {
        use axum::extract::State as S;
        let state = Arc::new(AppState::default());
        let body = request(47, serde_json::json!({"villain": villain(0.5.into())}));
        if card_mb().is_none() {
            let reply = card(S(state.clone()), Json(body)).await.unwrap().0;
            assert_eq!(reply, serde_json::json!({"short": null}));
        }
        // what a run would refuse is refused here too
        let mut broken = request(47, serde_json::json!({}));
        broken.spot.range_ip = "ZZ".into();
        assert!(card(S(state.clone()), Json(broken)).await.is_err());
        let no_boards = request(47, serde_json::json!({"boards": []}));
        assert!(card(S(state), Json(no_boards)).await.is_err());
    }

    /// The engine's own plans, without a card.
    #[cfg(feature = "card")]
    mod measured {
        use super::*;

        /// One at a time: a request for another spot ends the one before.
        static ONE: Mutex<()> = Mutex::new(());

        fn needs(req: &ReportRequest) -> (Vec<Kind>, Vec<Need>) {
            let kinds = kinds(&report_boards(req).unwrap(), &ranges(req));
            let needs = needs_of(req, &kinds).unwrap();
            (kinds, needs)
        }

        /// Counting the others from one flop of each kind comes out as
        /// measuring every flop.
        #[test]
        fn one_flop_of_each_kind_stands_for_the_others() {
            let _one = lock_unpoisoned(&ONE);
            let more = serde_json::json!({"villain": villain(0.5.into())});
            let req = request(47, more.clone());
            let (kinds, counted) = needs(&req);
            let ways = |n: &Need, hands: f64| {
                let [whole, parts] = n.after.unwrap();
                [n.whole, n.parts, whole, parts].map(|mb| mb.on(hands))
            };
            let (cards, ranges) = (|b: &str| parse_cards(b).unwrap(), ranges(&req));
            let hands = |b: &str| hands_on(&ranges, &cards(b)) as f64;
            for (board, _) in report_boards(&req).unwrap().iter().step_by(6) {
                let mut alone = request(1, more.clone());
                alone.boards = Some(vec![board.clone()]);
                let real = ways(&needs(&alone).1[0], 1.0);
                let alike = |k: &Kind| suit_swaps(&cards(&k.board)) == suit_swaps(&cards(board));
                let at = kinds.iter().position(alike).unwrap();
                let count = ways(&counted[at], hands(board) / hands(&kinds[at].board));
                for (count, real) in count.into_iter().zip(real) {
                    let off = (count / real - 1.0).abs();
                    assert!(off < 0.04, "{board}: {count} counted, {real} measured");
                }
            }
        }

        #[test]
        fn what_a_report_adds_to_its_flops_is_counted() {
            let _one = lock_unpoisoned(&ONE);
            let of = |more: serde_json::Value| needs(&request(47, more)).1[0];
            let plain = of(serde_json::json!({}));
            assert!(plain.after.is_none());
            assert!(plain.parts.on(1.0) < plain.whole.on(1.0));
            // play is locked: whole only
            let model = of(serde_json::json!({"villain": villain(serde_json::Value::Null)}));
            let [whole, parts] = model.after.unwrap();
            assert_eq!(whole, plain.whole);
            assert!(parts.on(1.0) > plain.parts.on(1.0));
            let why = of(serde_json::json!({"why": true}));
            assert_eq!(why.after, model.after);
            // the dial keeps the villain's free play as well, at 100% it does
            // not: beside a flop that ran whole it takes what the margin left
            let trust = of(serde_json::json!({"villain": villain(0.5.into())}));
            let [whole_read, parts_read] = trust.after.unwrap();
            assert_eq!(whole_read.rest, -(GPU_MARGIN_MB as f64));
            assert!(whole_read.hands > whole.hands);
            assert!(parts_read.on(1.0) > parts.on(1.0));
            let full = of(serde_json::json!({"villain": villain(1.0.into())}));
            assert_eq!(full.after, model.after);
            // a size comparison has no WHY, and its smallest size is the largest tree
            let sweep = |sizes: &[f64]| {
                let sweep = serde_json::json!({"player": 1, "sizes": sizes});
                of(serde_json::json!({"why": true, "sweep": sweep}))
            };
            let both = sweep(&[150.0, 20.0]);
            assert!(both.after.is_none());
            assert_eq!(both.whole, sweep(&[20.0]).whole);
            assert!(both.whole.on(1.0) > sweep(&[150.0]).whole.on(1.0));
        }

        #[test]
        fn a_spot_is_measured_once_and_only_while_it_is_asked_about() {
            let _one = lock_unpoisoned(&ONE);
            let req = request(1, serde_json::json!({}));
            let (kinds, first) = needs(&req);
            // what is kept is what the next one gets, with other flops as well
            let mut kept = lock_unpoisoned(&LAST);
            let mark = mb(first[0].whole.hands + 1.0);
            kept.as_mut().unwrap().1[0].whole = mark;
            drop(kept);
            assert_eq!(needs(&req).1[0].whole, mark);
            let deeper = |stack: f64| {
                let mut other = req.clone();
                other.spot.effective_stack = stack;
                other
            };
            assert!(needs(&deeper(310.0)).1[0].whole != mark);

            // one spot waits for its turn while another is asked about
            let busy = lock_unpoisoned(&LAST);
            let (waits, again) = (deeper(320.0), kinds.clone());
            let waiting = std::thread::spawn(move || needs_of(&waits, &again).is_none());
            while !lock_unpoisoned(&ASKED).contains("320") {
                std::thread::yield_now();
            }
            *lock_unpoisoned(&ASKED) = "another".into();
            drop(busy);
            assert!(waiting.join().unwrap());
        }

        #[test]
        fn a_report_is_measured_against_the_card() {
            let _one = lock_unpoisoned(&ONE);
            let state = AppState::default();
            let req = request(47, serde_json::json!({}));
            let boards = report_boards(&req).unwrap();
            let with =
                |free, total| super::short(&state, &req, &boards, || Some((free, total)), || false);
            assert_eq!(with(24_000, 24_000), None);
            // the margin a flop's budget leaves free counts here too
            let least = needs(&req)
                .1
                .iter()
                .map(|n| n.parts.on(1.0))
                .fold(0.0, f64::max);
            let fits = least.ceil() as u64 + GPU_MARGIN_MB;
            assert_eq!(with(fits, fits), None);
            let short = with(fits - 2, fits - 2).unwrap();
            assert_eq!((short.flops, short.after, short.room), (47, 0, "most"));
            assert!((1..5).contains(&short.over), "{}", short.over);
            assert_eq!(with(fits - 2, 24_000).unwrap().room, "others");
            let busy = super::short(&state, &req, &boards, || Some((fits - 2, 24_000)), || true);
            assert_eq!(busy.unwrap().room, "beside");
            // without a card nothing is measured, let alone said
            *lock_unpoisoned(&ASKED) = "nothing".into();
            assert_eq!(super::short(&state, &req, &boards, || None, || false), None);
            assert_eq!(*lock_unpoisoned(&ASKED), "nothing");
            // the report itself says why a spot cannot be built
            let mut broken = req.clone();
            broken.spot.oop.pop();
            let tiny = || Some((1, 1));
            assert_eq!(super::short(&state, &broken, &boards, tiny, || false), None);
        }
    }
}
