//! What each hand is worth at a preflop decision: the EV view of the Preflop
//! Lab's grid. The numbers come from the average strategies the chart shows;
//! nothing here learns or prunes, and a solve goes on as if nobody had looked.
//!
//! Units and zero are those of [`PreflopSolver::gaps_and_evs`]: bb won or lost
//! over the whole hand, blinds and antes included (ICM bb equivalents with
//! payouts and bounties, a side game's money included in a game with one). So
//! a fold is not zero but exactly what the seat has put in: 0 for a seat with
//! nothing in the pot, -0.5 for the small blind, -1 for the big blind. With
//! payouts or a side game a folded seat still gains or pays by who wins the
//! pot, so there a fold is worth that much more or less.

use super::{leaf3::Leaf3State, CheckpointNeeds, PreflopSolver, KIND_ACTION, NUM_CLASSES, STOPPED};

/// Why a decision has no EVs to show, for the page to say.
const TRUST_NOTE: &str =
    "No EVs with Trust the read under 100%: the opponents are then part their model, part the solver.";

/// EVs at one decision, for the seat to act.
#[derive(Debug, Clone, PartialEq)]
pub struct PreflopNodeEvs {
    /// Each action's value to each class (`na x 169`, action-major like
    /// `PreflopNodeView::strategy`): [`PreflopSolver::action_values`].
    pub actions: Vec<Option<f32>>,
    /// What each class makes as the chart plays it, here and for the rest of
    /// the hand: `traverse` mode 1 from this decision. At a seat's first
    /// decision this averages over its range to the seat's EV. A hand's best
    /// action is worth more by what the seat still gives up with the hand.
    ///
    /// `None`, never 0, where there is nothing to price: the class does not
    /// get here, it has no strategy of its own here (the chart would show the
    /// uniform fallback), or no hands of the others can sit beside it.
    pub hands: Vec<Option<f32>>,
    /// Set when `hands` is empty for every class for a reason of the table's.
    pub note: Option<&'static str>,
}

impl PreflopSolver {
    /// [`Self::measured_node_evs_for`] for a chart: `None` as soon as `wanted`
    /// says that something else waits for the game. The game is then as it was.
    pub fn chart_evs(
        &mut self,
        path: &[usize],
        hands: bool,
        wanted: fn() -> bool,
    ) -> Result<Option<PreflopNodeEvs>, String> {
        /// Takes `wanted` off again, after a panic too: left on, it would cut
        /// the rounds of the next solve short at every click.
        struct Asked<'a>(&'a mut PreflopSolver);
        impl Drop for Asked<'_> {
            fn drop(&mut self) {
                self.0.ev_waiter = None;
            }
        }
        if wanted() {
            return Ok(None);
        }
        self.ev_waiter = Some(wanted);
        match Asked(self).0.measured_node_evs_for(path, hands) {
            Err(e) if e == STOPPED => Ok(None),
            evs => evs.map(Some),
        }
    }

    /// [`Self::node_evs`] with the flops priced for the ranges as they are
    /// now: a lock or a player's rules set since the last solve have moved the
    /// ranges that the learned values were worked out for. The next solve goes
    /// on from the values it had, as if nobody had looked.
    pub fn measured_node_evs(&mut self, path: &[usize]) -> Result<PreflopNodeEvs, String> {
        self.measured_node_evs_for(path, true)
    }

    /// [`Self::measured_node_evs`], skipping per-hand `avg` EVs when
    /// `need_hands` is `false` (for callers like My Hands that only read
    /// `actions`).
    pub fn measured_node_evs_for(
        &mut self,
        path: &[usize],
        need_hands: bool,
    ) -> Result<PreflopNodeEvs, String> {
        let (node, _) = self.walk(path)?;
        if self.nodes[node].kind != KIND_ACTION {
            return Err("no decision at the end of this line".into());
        }
        self.leaf_measure_begin();
        // the three-player net has no begin and end: the flops behind this
        // decision, priced now, stand in for all of the solve's until the
        // answer is there
        let stale = self.leaf3.as_ref().filter(|_| self.leaf3_values_stale());
        let behind = stale.map(|st| self.leaf3_behind(st, node));
        let behind = behind.filter(|st| !st.nodes.is_empty());
        let solve = behind.and_then(|now| self.leaf3.replace(Box::new(now)));
        if solve.is_some() {
            self.refresh_leaf3_values();
        }
        let evs = self.node_evs_for(path, need_hands);
        if solve.is_some() {
            self.leaf3 = solve;
        }
        self.leaf_measure_end();
        evs
    }

    /// The three-player net with the flops behind `node` alone, still to be
    /// priced: to run it on every flop of a big game takes seconds.
    fn leaf3_behind(&self, st: &Leaf3State, node: usize) -> Leaf3State {
        let mut out = Leaf3State {
            net: st.net.clone(),
            slot: vec![u32::MAX; st.slot.len()], // no learned flop, as in leaf3.rs
            nodes: Vec::new(),
            seats: Vec::new(),
            corr: Vec::new(),
            refreshes: 0,
            interval: st.interval,
            fresh_at: None,
            version: st.version,
        };
        // (the last one first onto the pile: the flops come in the order of the nodes)
        let mut todo = vec![node];
        while let Some(i) = todo.pop() {
            let actions = (0..self.nodes[i].actions.len()).rev();
            todo.extend(actions.map(|a| self.child(i, a)));
            if let Some(&seats) = st.seats.get(st.slot[i] as usize) {
                out.slot[i] = out.nodes.len() as u32;
                out.nodes.push(i as u32);
                out.seats.push(seats);
            }
        }
        out
    }

    /// EVs of every hand class at `path`'s decision.
    pub fn node_evs(&self, path: &[usize]) -> Result<PreflopNodeEvs, String> {
        self.node_evs_for(path, true)
    }

    /// EVs at `path`'s decision, optionally skipping the per-hand `avg`
    /// evaluation when `need_hands` is `false`.
    ///
    /// When the game has no seven-deuce side game, no terminal evaluator reads
    /// the acting seat's own reach (`reaches[p]`), so both `actions` (best
    /// reply after each action) and `hands` (played strategy from here on) are
    /// computed in a single paired `traverse_checkpoint` pass over the children.
    /// A seven-deuce flop depends on the seat's own range reaching it, so only
    /// that game uses a separate `avg` pass when `hands` are needed.
    pub fn node_evs_for(&self, path: &[usize], need_hands: bool) -> Result<PreflopNodeEvs, String> {
        let (node, mut reaches) = self.walk(path)?;
        let nd = &self.nodes[node];
        if nd.kind != KIND_ACTION {
            return Err("no decision at the end of this line".into());
        }
        let p = nd.actor as usize;
        let na = nd.actions.len();
        let br_mode = if self.constrained_br(p) { 3 } else { 2 };
        let mass = self.opponent_mass(p, &reaches);

        // a modeled seat is then a mix of its model and a type that adapts,
        // and the values below are against the model alone
        let mixed = self.rnr_active().is_some_and(|(trust, _)| trust < 1.0);
        let forced = self.forced_sigma(node);
        let has_forced = forced.is_some();
        // SAFETY: read-only query on the idle solver
        let sums = unsafe { self.strat_sum.slice() };
        let any_hand = need_hands
            && !mixed
            && (0..NUM_CLASSES).any(|h| {
                reaches[p][h] > 0.0
                    && mass[h] > Self::MIN_EV_MASS
                    && (has_forced || Self::strategy_mass(nd, sums, h).is_some())
            });

        let (actions, played) = if self.seven_deuce.is_none() {
            let sigma = any_hand.then(|| forced.unwrap_or_else(|| self.average_strategy(node)));
            let mut actions = Vec::with_capacity(na * NUM_CLASSES);
            let mut played = vec![0f32; NUM_CLASSES];
            for a in 0..na {
                let zero_a = sigma.as_ref().is_some_and(|s| {
                    self.prune
                        && na > 1
                        && s[a * NUM_CLASSES..(a + 1) * NUM_CLASSES]
                            .iter()
                            .all(|&x| x == 0.0)
                });
                let mut r = reaches.to_vec();
                let values = self
                    .traverse_checkpoint(
                        self.child(node, a),
                        p,
                        &mut r,
                        br_mode,
                        CheckpointNeeds {
                            br: true,
                            avg: any_hand && !zero_a,
                        },
                        0,
                    )
                    .ok_or(STOPPED)?;
                let br = values.br.expect("requested best-reply values");
                for h in 0..NUM_CLASSES {
                    actions.push(
                        (mass[h] > Self::MIN_EV_MASS).then(|| (br[h] as f64 / mass[h]) as f32),
                    );
                }
                if let Some(sigma) = &sigma {
                    let avg = values.avg.as_deref();
                    for h in 0..NUM_CLASSES {
                        played[h] += sigma[a * NUM_CLASSES + h] * avg.map_or(0.0, |v| v[h]);
                    }
                }
            }
            (actions, played)
        } else {
            let actions = self.decision_values(node, &reaches, &mass, br_mode)?;
            let played = if any_hand {
                self.traverse_checkpoint(
                    node,
                    p,
                    &mut reaches,
                    2,
                    CheckpointNeeds {
                        br: false,
                        avg: true,
                    },
                    0,
                )
                .and_then(|values| values.avg)
                .ok_or(STOPPED)?
            } else {
                vec![0f32; NUM_CLASSES]
            };
            (actions, played)
        };

        let hands = if any_hand {
            (0..NUM_CLASSES)
                .map(|h| {
                    let here = reaches[p][h] > 0.0
                        && mass[h] > Self::MIN_EV_MASS
                        && (has_forced || Self::strategy_mass(nd, sums, h).is_some());
                    here.then(|| (played[h] as f64 / mass[h]) as f32)
                        .filter(|v| v.is_finite())
                })
                .collect()
        } else {
            vec![None; NUM_CLASSES]
        };
        Ok(PreflopNodeEvs {
            actions,
            hands,
            note: (need_hands && mixed).then_some(TRUST_NOTE),
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, OnceLock};

    use serde_json::json;

    use super::super::{
        equity::{class_prob, EquityTable},
        *,
    };

    const AA: usize = 168;

    fn table() -> Arc<EquityTable> {
        static T: OnceLock<Arc<EquityTable>> = OnceLock::new();
        T.get_or_init(|| Arc::new(EquityTable::build(200))).clone()
    }

    /// BTN, SB and BB, 8 bb deep, with `extra` on top.
    fn game(extra: serde_json::Value) -> PreflopSolver {
        let mut cfg = json!({
            "positions": ["BTN", "SB", "BB"], "posts": [0.0, 0.5, 1.0], "stack": 8.0,
            "limp": true, "open_raises": [2.0], "raise_mults": [3.0], "max_raises": 2,
            "add_allin": true, "realization": "raw"
        });
        for (k, v) in extra.as_object().unwrap() {
            cfg[k] = v.clone();
        }
        PreflopSolver::new(serde_json::from_value(cfg).unwrap(), table()).unwrap()
    }

    /// One game for each kind of money a pot can pay, part of the way through
    /// its solve (past the rounds that never prune).
    fn games() -> Vec<(&'static str, PreflopSolver)> {
        let payouts = json!({"payouts": [50.0, 30.0, 20.0]});
        let bounties = json!({"payouts": [50.0, 30.0, 20.0],
            "bounties": {"seats": [12.0, 5.0, 8.0], "paid": 0.5}});
        let squid = json!({"kind": "squid", "amount": 2.0, "held": [1, 0, 0]});
        let mut games: Vec<_> = [
            ("cash", json!({"rake_pct": 5.0, "rake_cap": 0.5})),
            (
                "blockers",
                json!({"rake_pct": 5.0, "card_removal": true, "ante": 0.25}),
            ),
            ("payouts", json!({"icm": payouts})),
            (
                "payouts, blockers",
                json!({"icm": payouts, "card_removal": true}),
            ),
            ("bounties", json!({"icm": bounties})),
            (
                "bounties, blockers",
                json!({"icm": bounties, "card_removal": true}),
            ),
            ("squid", json!({"side_game": squid})),
            (
                "seven-deuce",
                json!({"side_game": {"kind": "seven_deuce", "amount": 3.0}}),
            ),
        ]
        .into_iter()
        .map(|(name, extra)| {
            let mut s = game(extra);
            for _ in 0..PRUNE_WARMUP + 8 {
                s.iterate();
            }
            (name, s)
        })
        .collect();
        // seats that do not play what they learned
        let mut held = game(json!({}));
        for _ in 0..PRUNE_WARMUP + 8 {
            held.iterate();
        }
        held.set_table_keep(vec![false, true, false], vec![None, None, Some(model())])
            .unwrap();
        held.lock_point(&[], None).unwrap();
        games.push(("a lock, a frozen seat and a model", held));
        games
    }

    /// A player who calls 40% and raises 20% with everything.
    fn model() -> SeatProfile {
        let policy = BucketPolicy {
            call: vec![0.4; NUM_CLASSES],
            raise: vec![0.2; NUM_CLASSES],
            jam: vec![0.0; NUM_CLASSES],
            raise_size: "max".into(),
            raise_sizes: vec![],
            raise_multiples: vec![],
        };
        SeatProfile {
            name: "model".into(),
            buckets: vec![Some(policy); NUM_BUCKETS],
            vs_raise_bands: None,
            postflop: None,
            limp_defense: None,
            response: None,
        }
    }

    /// Every decision of the tree: its path and node.
    fn decisions(s: &PreflopSolver) -> Vec<(Vec<usize>, usize)> {
        (0..s.nodes.len())
            .filter(|&node| s.nodes[node].kind == KIND_ACTION)
            .map(|node| (s.path_to_node(node).unwrap(), node))
            .collect()
    }

    fn action(s: &PreflopSolver, path: &[usize], kind: &str) -> usize {
        let (node, _) = s.walk(path).unwrap();
        let actions = &s.nodes[node].actions;
        actions
            .iter()
            .position(|a| a.kind == kind)
            .unwrap_or_else(|| panic!("no {kind} after {path:?}"))
    }

    /// The best action's value for a class.
    fn best(v: &PreflopNodeEvs, h: usize) -> f64 {
        v.actions[h..]
            .iter()
            .step_by(NUM_CLASSES)
            .map(|x| x.unwrap() as f64)
            .fold(f64::NEG_INFINITY, f64::max)
    }

    fn bits(v: &[Option<f32>]) -> Vec<Option<u32>> {
        v.iter().map(|x| x.map(f32::to_bits)).collect()
    }

    /// Every hand is still in the first seat's range at its first decision:
    /// there the EVs of the hands average to the EV the game reports for the
    /// seat, and what their best actions would add to it is the seat's gap.
    #[test]
    fn the_hands_average_to_the_seats_ev() {
        for (name, s) in games() {
            let (gaps, evs) = s.gaps_and_evs();
            let p = s.nodes[0].actor as usize;
            let v = s.node_evs(&[]).unwrap();
            let (mut ev, mut gap) = (0f64, 0f64);
            for h in 0..NUM_CLASSES {
                let hand = v.hands[h].unwrap_or_else(|| panic!("{name}: class {h}")) as f64;
                ev += class_prob(h) as f64 * hand;
                gap += class_prob(h) as f64 * (best(&v, h) - hand);
            }
            assert!((ev - evs[p]).abs() < 1e-6, "{name}: {ev} vs {}", evs[p]);
            if !s.constrained_br(p) {
                assert!((gap - gaps[p]).abs() < 1e-6, "{name}: {gap} vs {}", gaps[p]);
            }
        }
    }

    /// The seats behind get their first decision on many lines: their EV is
    /// put together from the hands' EVs on each of them, by the chance of the
    /// line, and from the pots that end before the seat acts.
    #[test]
    fn first_decisions_add_up_to_every_seats_ev() {
        fn from(s: &PreflopSolver, p: usize, path: &mut Vec<usize>) -> f64 {
            let (node, reaches) = s.walk(path).unwrap();
            let nd = &s.nodes[node];
            let weighted = |value: &dyn Fn(usize) -> f64| {
                (0..NUM_CLASSES)
                    .map(|h| class_prob(h) as f64 * value(h))
                    .sum()
            };
            if nd.kind != KIND_ACTION {
                let mut out = vec![0f32; NUM_CLASSES];
                s.terminal_value(node, p, &reaches, &mut out);
                return weighted(&|h| out[h] as f64);
            }
            if nd.actor as usize == p {
                let mass = s.opponent_mass(p, &reaches);
                let hands = s.node_evs(path).unwrap().hands;
                return weighted(&|h| hands[h].map_or(0.0, |v| v as f64 * mass[h]));
            }
            (0..nd.actions.len())
                .map(|a| {
                    path.push(a);
                    let value = from(s, p, path);
                    path.pop();
                    value
                })
                .sum()
        }
        for (name, s) in games() {
            let evs = s.evs();
            for (p, want) in evs.iter().enumerate() {
                let got = from(&s, p, &mut Vec::new());
                assert!(
                    (got - want).abs() < 1e-6,
                    "{name}, seat {p}: {got} vs {want}"
                );
            }
        }
    }

    /// At every decision of the tree a hand's EV is the solver's own average
    /// traversal for it, to the last bit, and the actions' are what My Hands
    /// gets. Looking leaves the solve as it was.
    #[test]
    fn every_decision_matches_the_solvers_traversal() {
        for (name, s) in games() {
            let before = s.arena_snapshot();
            let mut priced = 0;
            for (path, node) in decisions(&s) {
                let (_, mut reaches) = s.walk(&path).unwrap();
                let p = s.nodes[node].actor as usize;
                let mass = s.opponent_mass(p, &reaches);
                let plain = s.traverse(node, p, &mut reaches, 1, 0);
                let v = s.node_evs(&path).unwrap();
                assert_eq!(v.note, None);
                assert_eq!(bits(&v.actions), bits(&s.action_values(&path).unwrap()));
                for h in 0..NUM_CLASSES {
                    if let Some(got) = v.hands[h] {
                        let want = (plain[h] as f64 / mass[h]) as f32;
                        assert_eq!(got.to_bits(), want.to_bits(), "{name} {path:?} {h}");
                        priced += 1;
                    }
                }
            }
            assert!(priced > 2_000, "{name}: {priced}");
            assert!(before == s.arena_snapshot(), "{name}: the solve moved");
        }
    }

    /// EVs count from the start of the hand, like the seats' EVs: in a game
    /// for chips a fold costs what the seat has in, whatever it holds. Prizes
    /// and side games also pay a folded seat by who wins, so there it does not.
    #[test]
    fn a_fold_costs_what_the_seat_has_put_in() {
        for (name, s) in games() {
            let mut off = 0f64;
            for (path, node) in decisions(&s) {
                let nd = &s.nodes[node];
                let Some(fold) = nd.actions.iter().position(|a| a.kind == "fold") else {
                    continue;
                };
                let put = nd.invested[nd.actor as usize];
                let v = s.node_evs(&path).unwrap().actions;
                for v in v[fold * NUM_CLASSES..][..NUM_CLASSES].iter().flatten() {
                    off = off.max((*v as f64 + put).abs());
                }
            }
            if s.pays_beyond_chips() {
                assert!(off > 1e-3, "{name}: {off}");
            } else {
                assert!(off < 1e-6, "{name}: {off}");
            }
        }
        // the three seats of the plain game, first in
        let (_, s) = games().remove(0);
        let raise = action(&s, &[], "raise");
        for (path, want) in [(vec![], 0.0), (vec![0], -0.5), (vec![raise, 0], -1.0)] {
            let fold = action(&s, &path, "fold");
            let v = s.node_evs(&path).unwrap().actions[fold * NUM_CLASSES + AA];
            assert!((v.unwrap() - want).abs() < 1e-6, "{path:?}: {v:?}");
        }
    }

    /// A lock moves the ranges at the flops behind it before a solve has seen
    /// it. The EVs are for the ranges as they are now, as a measurement with
    /// both nets run again gives them, and the next solve is the same whether
    /// or not somebody looked.
    #[test]
    fn after_a_lock_the_flops_are_priced_for_the_new_ranges() {
        let average = |v: &PreflopNodeEvs| -> f64 {
            (0..NUM_CLASSES)
                .map(|h| class_prob(h) as f64 * v.hands[h].unwrap() as f64)
                .sum()
        };
        let solved = || {
            let mut s = game(json!({"stack": 20.0, "card_removal": true,
                "realization": "leafnet", "leaf_net_3p": "v1"}));
            for _ in 0..PRUNE_WARMUP + 8 {
                s.iterate();
            }
            s.leaf_settle(false); // as a finished solve is left
            s
        };
        let mut s = solved();
        let v = s.measured_node_evs(&[]).unwrap();
        assert_eq!(v, s.node_evs(&[]).unwrap(), "nothing to price anew");
        assert!((average(&v) - s.evs()[0]).abs() < 1e-6);

        // SB calls every button raise, so more flops are seen three ways
        let lock = |s: &mut PreflopSolver| {
            let raise = action(s, &[], "raise");
            let call = action(s, &[raise], "call");
            let na = s.nodes[s.walk(&[raise]).unwrap().0].actions.len();
            let calls = (0..na * NUM_CLASSES).map(|i| (i / NUM_CLASSES == call) as u8 as f32);
            s.lock_point_strategy(&[raise], calls.collect()).unwrap();
        };
        lock(&mut s);
        let old = s.evs()[0];
        let v = s.measured_node_evs(&[]).unwrap();
        assert_eq!(s.evs()[0], old, "the values are back");
        assert_eq!(v, s.measured_node_evs(&[]).unwrap());
        let mut fresh = solved();
        lock(&mut fresh);
        for s in [&mut s, &mut fresh] {
            for _ in 0..12 {
                s.iterate();
            }
        }
        assert!(s.arena_snapshot() == fresh.arena_snapshot());

        let mut settled = solved();
        lock(&mut settled);
        settled.leaf_settle(true);
        let now = settled.evs()[0];
        assert!((average(&v) - now).abs() < 1e-6, "{} vs {now}", average(&v));
        // each net has a part in it
        assert!((old - now).abs() > 1e-4, "{old} vs {now}");
        let mut two = solved();
        lock(&mut two);
        two.leaf_measure_begin();
        assert!((two.evs()[0] - now).abs() > 1e-5);
        two.leaf_measure_end();

        // the same at every decision, though only the flops behind it are priced
        for (path, _) in decisions(&settled) {
            let want = settled.node_evs(&path).unwrap();
            let got = two.measured_node_evs(&path).unwrap();
            assert_eq!(bits(&got.hands), bits(&want.hands), "{path:?}");
            assert_eq!(bits(&got.actions), bits(&want.actions), "{path:?}");
        }
        assert!(two.measured_node_evs(&[99]).is_err());
        assert!(two.measured_node_evs(&[0, 0]).is_err());
        assert!(
            two.leaf3_values_stale(),
            "the solve's own values are still there"
        );
    }

    /// `need_hands = false` matches `action_values` bit-for-bit across every
    /// game (including seven-deuce) while skipping the per-hand EVs.
    #[test]
    fn actions_only_skips_hands_and_matches_action_values() {
        for (name, s) in games() {
            for (path, _) in decisions(&s).into_iter().take(12) {
                let v = s.node_evs_for(&path, false).unwrap();
                assert_eq!(
                    bits(&v.actions),
                    bits(&s.action_values(&path).unwrap()),
                    "{name} {path:?}"
                );
                assert!(v.hands.iter().all(Option::is_none), "{name} {path:?}");
                assert_eq!(v.note, None, "{name} {path:?}");
            }
        }
    }

    /// In a solved game a hand gives up next to nothing by any action it
    /// really takes, on every line that is really played.
    #[test]
    fn played_actions_are_as_good_as_the_best_one_when_solved() {
        for extra in [
            json!({"rake_pct": 5.0, "rake_cap": 0.5}),
            json!({"card_removal": true}),
            json!({"icm": {"payouts": [50.0, 30.0, 20.0]}}),
        ] {
            let mut s = game(extra);
            for _ in 0..1500 {
                s.iterate();
            }
            let gap: f64 = s.br_gaps().iter().sum();
            assert!(gap < 0.002, "not solved: {gap}");
            let (mut checked, mut worst) = (0, 0f64);
            for (path, _) in decisions(&s) {
                let view = s.node_view(&path).unwrap();
                let (reach, strategy) = (view.reach.unwrap(), view.strategy);
                let Some(strategy) = strategy.filter(|_| view.branch_probability > 0.01) else {
                    continue;
                };
                let v = s.node_evs(&path).unwrap();
                for h in (0..NUM_CLASSES).filter(|&h| reach[h] > 0.5) {
                    let best = best(&v, h);
                    // the chart's own play is never worth more than the best action
                    let hand = v.hands[h].unwrap() as f64;
                    assert!(hand < best + 1e-5, "{path:?} {h}: {hand} vs {best}");
                    worst = worst.max(best - hand);
                    for a in (0..strategy.len()).step_by(NUM_CLASSES) {
                        if strategy[a + h] > 0.05 {
                            worst = worst.max(best - v.actions[a + h].unwrap() as f64);
                            checked += 1;
                        }
                    }
                }
            }
            println!("gap {gap:.5}, {checked} played actions, the worst gives up {worst:.4} bb");
            assert!(checked > 1_000, "{checked}");
            assert!(worst < 0.03, "{worst}");
        }
    }

    /// A hand that is not here has no EV: not 0.00, not NaN. The same where
    /// the others never come, and where the chart has no strategy.
    #[test]
    fn a_hand_that_does_not_get_here_has_no_ev() {
        for removal in [false, true] {
            let mut s = game(json!({"card_removal": removal}));
            for _ in 0..PRUNE_WARMUP + 8 {
                s.iterate();
            }
            // BTN always raises aces; SB never does anything but fold to it
            let (limp, raise) = (action(&s, &[], "call"), action(&s, &[], "raise"));
            let na = s.nodes[0].actions.len();
            let mut open = vec![1.0; na * NUM_CLASSES];
            for a in 0..na {
                open[a * NUM_CLASSES + AA] = (a == raise) as u8 as f32;
            }
            s.lock_point_strategy(&[], open).unwrap();
            let sb = s.nodes[s.walk(&[raise]).unwrap().0].actions.len();
            let fold = action(&s, &[raise], "fold");
            let folds: Vec<f32> = (0..sb * NUM_CLASSES)
                .map(|i| (i / NUM_CLASSES == fold) as u8 as f32)
                .collect();
            s.lock_point_strategy(&[raise], folds).unwrap();

            let limped = [limp, 0, action(&s, &[limp, 0], "raise")];
            let v = s.node_evs(&limped).unwrap();
            assert_eq!(v.hands[AA], None, "aces never limped");
            assert!(v.hands[..AA].iter().all(Option::is_some));

            // SB does not re-raise, so BB never faces it, with any hand
            let reraised = [raise, action(&s, &[raise], "raise")];
            let v = s.node_evs(&reraised).unwrap();
            assert!(v.hands.iter().chain(&v.actions).all(Option::is_none));

            let mut empty = 0;
            for (path, _) in decisions(&s) {
                let v = s.node_evs(&path).unwrap();
                assert!(v
                    .hands
                    .iter()
                    .chain(&v.actions)
                    .flatten()
                    .all(|x| x.is_finite()));
                let reach = s.node_view(&path).unwrap().reach.unwrap();
                for (hand, reach) in v.hands.iter().zip(reach) {
                    assert!(reach > 0.0 || hand.is_none(), "{path:?}");
                    empty += hand.is_none() as usize;
                }
                assert!(!serde_json::to_string(&v.hands).unwrap().contains("NaN"));
            }
            assert!(empty > 0);
        }
        // before the first round there is no strategy to price
        let mut fresh = game(json!({}));
        let v = fresh.node_evs(&[]).unwrap();
        assert!(fresh.node_view(&[]).unwrap().strategy_note.is_some());
        assert!(v.hands.iter().all(Option::is_none));
        assert!(v.actions.iter().all(Option::is_some));
        // a locked decision has one from the start
        let any = vec![1.0; v.actions.len()];
        fresh.lock_point_strategy(&[], any).unwrap();
        let v = fresh.node_evs(&[]).unwrap();
        assert!(v.hands.iter().all(Option::is_some));
        // no decision there, and a solve being stopped
        assert!(fresh.node_evs(&[99]).is_err());
        assert!(fresh.node_evs(&[0, 0]).is_err());
        let mut stopped = game(json!({}));
        stopped.set_stop_flag(Some(Arc::new(AtomicBool::new(true))));
        assert!(stopped.node_evs(&[]).is_err());
    }

    /// Under the trust dial a modeled seat is part its model, part a type
    /// that adapts: no EV rather than one against the model alone. At 100%
    /// the model is who HERO plays.
    #[test]
    fn a_half_trusted_model_has_no_evs() {
        let mut s = game(json!({}));
        s.set_table(vec![false; 3], vec![None, Some(model()), None])
            .unwrap();
        for _ in 0..20 {
            s.iterate();
        }
        s.set_hero(Some(0)).unwrap();
        for trust in [None, Some(1.0), Some(0.5)] {
            s.set_trust(trust).unwrap();
            for _ in 0..20 {
                s.iterate();
            }
            let v = s.node_evs(&[]).unwrap();
            assert_eq!(bits(&v.actions), bits(&s.action_values(&[]).unwrap()));
            if trust == Some(0.5) {
                assert!(v.hands.iter().all(Option::is_none) && v.note.is_some());
                continue;
            }
            assert_eq!(v.note, None);
            let ev: f64 = (0..NUM_CLASSES)
                .map(|h| class_prob(h) as f64 * v.hands[h].unwrap() as f64)
                .sum();
            assert!((ev - s.evs()[0]).abs() < 1e-6, "trust {trust:?}");
        }
    }

    /// A chart stands back for whatever wants the game, half way too, and
    /// leaves it as it was: with the answer it would have had, and with
    /// nothing that could stop a later solve.
    #[test]
    fn a_chart_gives_way_and_leaves_the_game_alone() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static ASKED: AtomicU32 = AtomicU32::new(0);
        fn soon() -> bool {
            ASKED.fetch_add(1, Ordering::SeqCst) >= 3
        }
        fn broken() -> bool {
            assert!(ASKED.fetch_add(1, Ordering::SeqCst) < 3, "on purpose");
            false
        }
        for ((name, mut s), (_, mut undisturbed)) in games().into_iter().zip(games()) {
            let want = s.measured_node_evs(&[]).unwrap();
            assert_eq!(s.chart_evs(&[], true, || true).unwrap(), None);
            ASKED.store(0, Ordering::SeqCst);
            assert_eq!(s.chart_evs(&[], true, soon).unwrap(), None, "{name}");
            assert!(ASKED.load(Ordering::SeqCst) > 3, "{name}: not half way");
            ASKED.store(0, Ordering::SeqCst);
            let crash = std::panic::AssertUnwindSafe(|| s.chart_evs(&[], true, broken));
            assert!(std::panic::catch_unwind(crash).is_err());
            assert!(!s.stop_requested(), "{name}: the crash stayed behind");
            let got = s.chart_evs(&[], true, || false).unwrap().unwrap();
            assert_eq!(bits(&got.actions), bits(&want.actions), "{name}");
            assert_eq!(bits(&got.hands), bits(&want.hands), "{name}");
            assert!(s.chart_evs(&[99], true, || false).is_err());
            for game in [&mut s, &mut undisturbed] {
                game.iterate();
            }
            let [after, same] = [&s, &undisturbed].map(|g| g.node_evs(&[]).unwrap());
            assert_eq!(bits(&after.actions), bits(&same.actions), "{name}");
            assert_eq!(bits(&after.hands), bits(&same.hands), "{name}");
        }
    }
}
