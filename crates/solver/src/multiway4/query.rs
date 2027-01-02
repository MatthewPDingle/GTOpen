//! Read a concrete (possibly nonrepresentative) public line. Range
//! aggregates condition on reach times the three opponents' valid mass.

use super::{
    eval,
    solver::Mw4Solver,
    tree::{Kind, NP},
};
use crate::{
    cards::{card_from_str, card_mask, card_to_string, combo_to_string, parse_cards},
    exit::Exit,
    query::{
        normalize_freqs, rake_to_target, ActionView, ExploitHandView, ExploitView, HandView,
        LockMode, PathStep, PlayerView,
    },
    tree::Action,
};
use rayon::prelude::*;
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct Mw4NodeView {
    pub node_type: String,
    pub street: u8,
    pub board: Vec<String>,
    pub pot: f64,
    /// What winning that pot is worth to each player, in the units of the
    /// EVs, where that is not the pot itself.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worth: Option<[f64; NP]>,
    pub put: [f64; NP],
    pub live: [bool; NP],
    pub player: Option<u8>,
    pub actions: Vec<ActionView>,
    pub available_cards: Option<Vec<String>>,
    pub players: [PlayerView; NP],
    pub locked: bool,
}

struct Line {
    idx: usize,
    board: usize,
    /// Who p can give the pot up to. Where the last fold ended the hand
    /// this still has the player who made it.
    rivals: u8,
    reach: [Vec<f64>; NP],
}

impl Line {
    fn weights(&self) -> eval::Reach<'_> {
        self.reach.each_ref().map(Vec::as_slice)
    }
}

struct Prices {
    valid: Vec<f64>,
    /// EV and BR rows, measured from giving up the pot as in Browse.
    rows: Vec<f64>,
    actions: Vec<Vec<f64>>,
}

/// Scale the existing mix first. When pure hands make that target
/// infeasible, transfer the remaining excess to the underweight actions
/// in proportion to their deficits. Preserve each hand's total probability.
fn range_lock(sigma: &mut [f32], weights: &[f32], target: &[f32]) {
    let nh = weights.len();
    rake_to_target(sigma, target.len(), nh, weights, target);
    let total = weights.iter().map(|&w| w as f64).sum::<f64>();
    let mut keep = vec![1.0; target.len()];
    let mut need = vec![0.0; target.len()];
    for (a, row) in sigma.chunks_exact(nh).enumerate() {
        let freq = row
            .iter()
            .zip(weights)
            .map(|(&s, &w)| s as f64 * w as f64)
            .sum::<f64>()
            / total;
        if freq > target[a] as f64 {
            keep[a] = target[a] as f64 / freq;
        } else {
            need[a] = target[a] as f64 - freq;
        }
    }
    let deficit = need.iter().sum::<f64>();
    if deficit < 1e-7 {
        return;
    }
    for i in 0..nh {
        let moved = keep
            .iter()
            .enumerate()
            .map(|(a, k)| sigma[a * nh + i] as f64 * (1.0 - k))
            .sum::<f64>();
        for (a, v) in sigma[i..].iter_mut().step_by(nh).enumerate() {
            *v = (*v as f64 * keep[a] + moved * need[a] / deficit) as f32;
        }
    }
}

/// Take what giving up the pot is worth off the EV and the BR row.
fn from_giving_up(rows: &mut [f64], zero: &[f64]) {
    for row in rows.chunks_exact_mut(zero.len()) {
        for (v, z) in row.iter_mut().zip(zero) {
            *v -= z;
        }
    }
}

impl Prices {
    fn get(&self, row: &[f64], i: usize, br: bool) -> Option<f32> {
        (self.valid[i] > 0.0)
            .then(|| (row[i + usize::from(br) * self.valid.len()] / self.valid[i]) as f32)
    }
}

impl Mw4Solver {
    fn line(&self, path: &[PathStep]) -> Result<Line, String> {
        let spot = &self.spot;
        let mut line = Line {
            idx: 0,
            board: 0,
            rivals: 0,
            reach: spot.weights.clone(),
        };
        let mut before = 0;
        for (i, step) in path.iter().enumerate() {
            let node = &spot.tree.nodes[line.idx];
            before = node.live;
            match (node.kind, step) {
                (Kind::Action(p), PathStep::Action { index }) => {
                    let &(_, child) = node
                        .actions
                        .get(*index)
                        .ok_or_else(|| format!("invalid action at step {i}"))?;
                    let sigma = self.average(line.idx, line.board);
                    let start = *index * line.reach[p].len();
                    for (w, x) in line.reach[p].iter_mut().zip(&sigma[start..]) {
                        *w *= f64::from(*x);
                    }
                    line.idx = child;
                }
                (Kind::Chance(child), PathStep::Card { card }) => {
                    let c = card_from_str(card)?;
                    let d = spot.boards[line.board]
                        .next
                        .iter()
                        .find(|d| d.card == c)
                        .ok_or_else(|| format!("card {card} cannot be dealt at step {i}"))?;
                    for (hs, reach) in spot.hands.iter().zip(&mut line.reach) {
                        for (h, w) in hs.iter().zip(reach) {
                            if h.mask & card_mask(c) != 0 {
                                *w = 0.0;
                            }
                        }
                    }
                    line.board = d.board;
                    line.idx = child;
                }
                _ => return Err(format!("invalid path step {i}")),
            }
        }
        let node = &spot.tree.nodes[line.idx];
        line.rivals = if node.kind == Kind::Fold {
            before
        } else {
            node.live
        };
        Ok(line)
    }

    fn describe(&self, l: &Line) -> (String, Option<u8>, Vec<ActionView>, bool) {
        let node = &self.spot.tree.nodes[l.idx];
        let p = match node.kind {
            Kind::Action(p) => p,
            kind => {
                let name = match kind {
                    Kind::Chance(_) => "chance",
                    Kind::Fold => "terminal_fold",
                    _ => "terminal_showdown",
                };
                return (name.into(), None, vec![], false);
            }
        };
        let cfg = &self.spot.config.tree;
        let actions = node
            .actions
            .iter()
            .map(|&(a, child)| {
                let put = self.spot.tree.nodes[child].put[p];
                let (kind, amount) = match a {
                    Action::Check => ("check", 0.0),
                    Action::Fold => ("fold", 0.0),
                    Action::Call(_) => ("call", put - node.put[p]),
                    Action::Bet(x) => ("bet", x),
                    Action::Raise(x) => ("raise", x),
                };
                let all = put + 1e-9 >= cfg.root_put() + cfg.stacks[p];
                ActionView {
                    label: a.label(node.put.iter().sum(), all),
                    kind: kind.into(),
                    amount,
                }
            })
            .collect();
        (
            "action".into(),
            Some(p as u8),
            actions,
            self.locks.contains_key(&self.lock_id(l.idx, l.board)),
        )
    }

    /// Giving up the pot where p cannot fold, as a row of `measure`.
    fn fold_row(&self, l: &Line, p: usize, valid: &[f64]) -> Vec<f64> {
        let spot = &self.spot;
        let lost = spot.payoffs.given_up(&spot.tree.nodes[l.idx], l.rivals, p);
        valid.iter().map(|v| lost * v).collect()
    }

    /// What winning the pot as it lies on a line is worth to each player over
    /// giving it up. `None` where that is the pot itself.
    fn pot_worth(&self, l: &Line) -> Option<[f64; NP]> {
        let spot = &self.spot;
        let icm = spot.config.tree.icm.as_ref();
        icm.filter(|icm| !icm.winner_take_all())?;
        let node = &spot.tree.nodes[l.idx];
        let mut worth = [0.0; NP];
        for (p, worth) in worth.iter_mut().enumerate() {
            *worth = spot.payoffs.pot_worth(node, l.rivals, p)?;
        }
        Some(worth)
    }

    /// Not to be used once `exit` was taken.
    fn prices(&self, l: &Line, p: usize, exit: &Exit<'_>) -> Prices {
        let spot = &self.spot;
        let node = &spot.tree.nodes[l.idx];
        let valid = eval::compatible_mass_unchecked(spot, l.board, p, l.weights());
        let nh = valid.len();
        let prizes = spot.config.tree.icm.is_some();
        let value = |child: usize| {
            let mut rows = self.measure(child, l.board, p, l.weights(), exit);
            // Chips: both rows become the share of the pot at this node.
            // Prizes: they stay the change since the root until below.
            if !prizes {
                let shift = node.put[p] - spot.tree.nodes[child].put[p];
                for row in rows.chunks_exact_mut(nh) {
                    for (v, w) in row.iter_mut().zip(&valid) {
                        *v += shift * w;
                    }
                }
            }
            rows
        };
        if node.kind != Kind::Action(p) {
            let mut rows = value(l.idx);
            if prizes {
                from_giving_up(&mut rows, &self.fold_row(l, p, &valid));
            }
            return Prices {
                rows,
                valid,
                actions: vec![],
            };
        }
        let children = node.actions.par_iter();
        let mut actions: Vec<_> = children.map(|&(_, i)| value(i)).collect();
        if prizes {
            // What the others do after p folds depends on the cards p holds,
            // so a fold has its own price for each hand.
            let fold = node.actions.iter().position(|(a, _)| *a == Action::Fold);
            let zero = match fold {
                Some(a) => actions[a][..nh].to_vec(),
                None => self.fold_row(l, p, &valid),
            };
            for rows in &mut actions {
                from_giving_up(rows, &zero);
            }
        }
        let sigma = self.average(l.idx, l.board);
        let locked = self.locks.contains_key(&self.lock_id(l.idx, l.board));
        let mut rows = vec![0.0; 2 * nh];
        if !locked {
            rows[nh..].fill(f64::NEG_INFINITY);
        }
        for (v, s) in actions.iter().zip(sigma.chunks_exact(nh)) {
            for i in 0..nh {
                rows[i] += s[i] as f64 * v[i];
                if locked {
                    rows[nh + i] += s[i] as f64 * v[nh + i];
                } else {
                    rows[nh + i] = rows[nh + i].max(v[nh + i]);
                }
            }
        }
        Prices {
            valid,
            rows,
            actions,
        }
    }

    /// Full-precision valid masses along a public path, in root combo order.
    /// Use these for aggregates when a product of three opponent weights
    /// can underflow the shared HandView and ExploitHandView f32 fields.
    pub fn compatible_mass(&self, path: &[PathStep], p: usize) -> Result<Vec<f64>, String> {
        if p >= NP {
            return Err("expected a seat in 0..4".into());
        }
        let l = self.line(path)?;
        Ok(eval::compatible_mass_unchecked(
            &self.spot,
            l.board,
            p,
            l.weights(),
        ))
    }

    /// Each seat's weights once the play on this line has come here.
    pub fn reach_at(&self, path: &[PathStep]) -> Result<[Vec<f64>; NP], String> {
        Ok(self.line(path)?.reach)
    }

    /// The play locked at this decision, one row per action.
    pub fn lock_at(&self, path: &[PathStep]) -> Result<Option<&[f32]>, String> {
        let l = self.line(path)?;
        let lock = self.locks.get(&self.lock_id(l.idx, l.board));
        Ok(lock.map(Vec::as_slice))
    }

    pub fn node_view(&self, path: &[PathStep]) -> Result<Mw4NodeView, String> {
        Ok(self.node_view_until(path, &|| false)?.unwrap())
    }

    /// `node_view`, or None when `quit` said so before it was done. Early on
    /// a flop it prices the whole tree, which can take as long as a round.
    pub fn node_view_until(
        &self,
        path: &[PathStep],
        quit: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<Mw4NodeView>, String> {
        let exit = Exit::when(quit);
        let l = self.line(path)?;
        let spot = &self.spot;
        let b = &spot.boards[l.board];
        let node = &spot.tree.nodes[l.idx];
        let (node_type, player, actions, locked) = self.describe(&l);
        let live = std::array::from_fn(|i| node.live & (1 << i) != 0);
        let player_view = |p| {
            let (v, eq) = rayon::join(
                || self.prices(&l, p, &exit),
                || eval::equity(spot, l.board, node.live, p, l.weights(), &exit),
            );
            let nh = v.valid.len();
            let sigma = (node.kind == Kind::Action(p)).then(|| self.average(l.idx, l.board));
            let hands = spot.hands[p]
                .iter()
                .enumerate()
                .map(|(i, h)| HandView {
                    c1: h.c1,
                    c2: h.c2,
                    combo: combo_to_string(h.c1, h.c2),
                    weight: h.weight,
                    reach: l.reach[p][i] as f32,
                    valid: v.valid[i] as f32,
                    eq: (live[p] && v.valid[i] > 0.0).then(|| (eq[i] / v.valid[i]) as f32),
                    ev: v.get(&v.rows, i, false).filter(|_| live[p]),
                    strategy: sigma
                        .as_ref()
                        .map(|s| s[i..].iter().step_by(nh).copied().collect()),
                    evs: sigma
                        .as_ref()
                        .map(|_| v.actions.iter().map(|a| v.get(a, i, false)).collect()),
                })
                .collect();
            PlayerView { hands }
        };
        // A river has no cards left to share among the threads, its seats do.
        let players: Vec<_> = (0..NP).into_par_iter().map(player_view).collect();
        if exit.left() {
            return Ok(None);
        }
        Ok(Some(Mw4NodeView {
            node_type,
            player,
            actions,
            live,
            locked,
            players: players.try_into().unwrap(),
            street: node.street,
            pot: node.put.iter().sum(),
            worth: self.pot_worth(&l),
            put: node.put,
            board: spot
                .board
                .iter()
                .chain(&b.dealt)
                .copied()
                .map(card_to_string)
                .collect(),
            available_cards: matches!(node.kind, Kind::Chance(_))
                .then(|| b.next.iter().map(|d| card_to_string(d.card)).collect()),
        }))
    }

    pub fn exploit_view(&self, path: &[PathStep], p: usize) -> Result<ExploitView, String> {
        Ok(self.exploit_view_until(path, p, &|| false)?.unwrap())
    }

    /// `exploit_view`, or None when `quit` said so before it was done.
    pub fn exploit_view_until(
        &self,
        path: &[PathStep],
        p: usize,
        quit: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<ExploitView>, String> {
        if p >= NP {
            return Err("exploiter must be a seat in 0..4".into());
        }
        let l = self.line(path)?;
        let exit = Exit::when(quit);
        let v = self.prices(&l, p, &exit);
        if exit.left() {
            return Ok(None);
        }
        let (node_type, player, actions, locked) = self.describe(&l);
        let nh = v.valid.len();
        let mut total = 0.0;
        let mut sums = [0.0; 2];
        let hands = self.spot.hands[p]
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let cur_ev = v.get(&v.rows, i, false);
                let br_ev = v.get(&v.rows, i, true);
                let br_strategy = (!v.actions.is_empty()).then(|| {
                    if locked {
                        return self.locks[&self.lock_id(l.idx, l.board)][i..]
                            .iter()
                            .step_by(nh)
                            .copied()
                            .collect();
                    }
                    let best = |a: &Vec<f64>| a[nh + i] == v.rows[nh + i];
                    let ties = v.actions.iter().filter(|a| best(a)).count();
                    v.actions
                        .iter()
                        .map(|a| if best(a) { 1.0 / ties as f32 } else { 0.0 })
                        .collect()
                });
                let w = l.reach[p][i];
                total += w * v.valid[i];
                sums[0] += w * v.rows[i];
                sums[1] += w * v.rows[nh + i];
                ExploitHandView {
                    c1: h.c1,
                    c2: h.c2,
                    combo: combo_to_string(h.c1, h.c2),
                    weight: h.weight,
                    reach: l.reach[p][i] as f32,
                    valid: v.valid[i] as f32,
                    cur_ev,
                    br_ev,
                    gain: br_ev.zip(cur_ev).map(|(x, y)| x - y),
                    evs: br_strategy
                        .as_ref()
                        .map(|_| v.actions.iter().map(|a| v.get(a, i, true)).collect()),
                    br_strategy,
                }
            })
            .collect();
        let avg = |x: f64| (total > 0.0).then(|| (x / total) as f32);
        Ok(Some(ExploitView {
            node_type,
            player,
            actions,
            locked,
            hands,
            exploiter: p as u8,
            avg_cur_ev: avg(sums[0]),
            avg_br_ev: avg(sums[1]),
            avg_gain: avg(sums[1] - sums[0]),
        }))
    }

    /// Locks are local to the specified public line and bind every hand
    /// at the node. Expand suit twins first: even a one-combo edit is legal.
    pub fn lock_node(&mut self, path: &[PathStep], mode: LockMode) -> Result<(), String> {
        let l = self.line(path)?;
        let node = &self.spot.tree.nodes[l.idx];
        let Kind::Action(p) = node.kind else {
            return Err("expected a decision".into());
        };
        let (na, nh) = (node.actions.len(), self.spot.hands[p].len());
        let mut sigma = self.solved(l.idx, l.board);
        match mode {
            LockMode::Freeze => {}
            LockMode::Hands { edits } => {
                sigma = self.average(l.idx, l.board);
                for e in edits {
                    let combo = parse_cards(&e.combo)?;
                    if combo.len() != 2 {
                        return Err("expected one two-card combo".into());
                    }
                    let mask = card_mask(combo[0]) | card_mask(combo[1]);
                    let i = self.spot.hands[p]
                        .iter()
                        .position(|h| h.mask == mask && mask & self.spot.boards[l.board].mask == 0)
                        .ok_or_else(|| format!("{} is unavailable on this line", e.combo))?;
                    for (a, x) in normalize_freqs(&e.freqs, na)?.into_iter().enumerate() {
                        sigma[a * nh + i] = x;
                    }
                }
            }
            LockMode::Range { freqs } => {
                let target = normalize_freqs(&freqs, na)?;
                let valid = eval::compatible_mass_unchecked(&self.spot, l.board, p, l.weights());
                let weighted = valid.iter().zip(&l.reach[p]).map(|(m, &w)| *m * w);
                let peak = weighted.clone().fold(0.0, f64::max);
                if peak == 0.0 {
                    return Err("no range reaches this decision".into());
                }
                let weights: Vec<_> = weighted.map(|w| (w / peak) as f32).collect();
                range_lock(&mut sigma, &weights, &target);
            }
            LockMode::Fit { .. } => {
                return Err("four-player locks support Freeze, Range and Hands".into())
            }
        }
        self.set_use_isomorphism(false)?;
        self.locks
            .insert(self.lock_id(l.idx, l.board), sigma.to_vec());
        Ok(())
    }

    pub fn unlock_node(&mut self, path: &[PathStep]) -> Result<bool, String> {
        let l = self.line(path)?;
        if !matches!(self.spot.tree.nodes[l.idx].kind, Kind::Action(_)) {
            return Err("expected a decision".into());
        }
        Ok(self.locks.remove(&self.lock_id(l.idx, l.board)).is_some())
    }
}

#[test]
fn range_target_reallocates_pure_hands_and_preserves_simplex() {
    let mut mix = [1., 0., 0., 1., 0., 0.];
    let target = [0.2, 0.5, 0.3];
    range_lock(&mut mix, &[3., 1.], &target);
    for (row, want) in mix.as_chunks::<2>().0.iter().zip(target) {
        assert!(((row[0] * 3. + row[1]) / 4. - want).abs() < 1e-6);
    }
    for i in 0..2 {
        assert!((mix[i..].iter().step_by(2).sum::<f32>() - 1.).abs() < 1e-6);
    }
    assert!(mix.iter().all(|&x| (0.0..=1.0).contains(&x)));
}
