//! Read a concrete (possibly nonrepresentative) public line. Range
//! aggregates condition on reach times the three opponents' valid mass.

use super::{
    eval,
    solver::Mw4Solver,
    tree::{Kind, NP},
};
use crate::{
    cards::{
        card_from_str, card_mask, card_to_string, parse_cards, rank, suit, Card, RANK_CHARS,
        SUIT_CHARS,
    },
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

#[derive(Default)]
struct Prices {
    sigma: Option<crate::scratch::Buf>,
    valid: Vec<f64>,
    /// EV and, for Exploit, BR, measured from giving up the pot.
    rows: Vec<f64>,
    actions: Vec<Vec<f64>>,
}

// One allocation per hand, in the same high-card order as combo_to_string.
fn combo(c1: Card, c2: Card) -> String {
    let mut name = String::with_capacity(4);
    for c in [c1.max(c2), c1.min(c2)] {
        name.push(RANK_CHARS[rank(c) as usize]);
        name.push(SUIT_CHARS[suit(c) as usize]);
    }
    name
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

// An empty row is zero. A normal Browse read needs just one EV row per
// live seat. Exploit needs both EV and BR, but only for the chosen seat.
type Rows = [Vec<f64>; NP];

#[derive(Clone, Copy)]
struct Read<'a> {
    solver: &'a Mw4Solver,
    exit: &'a Exit<'a>,
    board: usize,
    reach: eval::Reach<'a>,
    seats: u8,
    br: bool,
    // Split the early betting decisions too, in particular on a river
    // where there are no cards left to distribute among workers.
    splits: u32,
    // A card dealt on the way to the selected node has no worker of
    // its own. Only count deals inside this query.
    inside_deal: bool,
}

fn mix(out: &mut [f64], values: &[f64], sigma: &[f32], free: bool) {
    let n = sigma.len();
    let (ev, br) = out.split_at_mut(n);
    for ((x, &s), &v) in ev.iter_mut().zip(sigma).zip(values) {
        *x += f64::from(s) * v;
    }
    for ((x, &s), &v) in br.iter_mut().zip(sigma).zip(&values[n..]) {
        if free {
            *x = x.max(v);
        } else {
            *x += f64::from(s) * v;
        }
    }
}

impl Read<'_> {
    // Sequential siblings share the allocation, never its contents.
    fn clear(self, out: &mut Rows) {
        for (p, row) in out.iter_mut().enumerate() {
            row.clear();
            if self.seats & (1 << p) != 0 {
                row.resize(
                    self.solver.spot.hands[p].len() * (1 + usize::from(self.br)),
                    0.,
                );
            }
        }
    }

    fn mirror(self, p: usize, row: &mut [f64]) {
        if self.solver.uses_isomorphism() {
            if let Some(m) = &self.solver.spot.boards[self.board].mirrors {
                for part in row.chunks_exact_mut(m[p].len()) {
                    for (i, &j) in m[p].iter().enumerate() {
                        part[i] = part[j];
                    }
                }
            }
        }
    }

    // Collect by deal index. Both the order of addition and when a suit
    // permutation is applied matter for the last bits. Check-down equity
    // counts actual runouts, even when the strategy uses representatives.
    fn deals(self, child: Option<usize>, out: &mut Rows) {
        let spot = &self.solver.spot;
        let (child, both) = match child {
            Some(i) => match spot.tree.nodes[i].kind {
                Kind::Chance(j) => (Some(j), true),
                _ => (Some(i), false),
            },
            None => (None, true),
        };
        let iso = child.is_some() && self.solver.uses_isomorphism();
        let (deals, denom) = spot.deals(self.board, both);
        let price = |i: usize, rows: &mut Rows| {
            let d = &deals[i];
            if (iso && d.rep != i) || self.exit.now() {
                return;
            }
            let sub = Read {
                board: d.board,
                splits: 0,
                inside_deal: true,
                ..self
            };
            if let Some(idx) = child {
                sub.walk(idx, None, rows);
            } else {
                *rows = sub.equity();
            }
        };
        let add = |out: &mut Rows, i: usize, values: &Rows| {
            let d = &deals[i];
            for (p, (dst, src)) in out.iter_mut().zip(values).enumerate() {
                if !iso || d.rep == i {
                    for (v, x) in dst.iter_mut().zip(src) {
                        *v += x;
                    }
                } else if !src.is_empty() {
                    let perm = &spot.group[d.perm].hands[p];
                    for (to, from) in dst
                        .chunks_exact_mut(perm.len())
                        .zip(src.chunks_exact(perm.len()))
                    {
                        for (v, &j) in to.iter_mut().zip(perm) {
                            *v += from[j];
                        }
                    }
                }
            }
        };
        // One task per turn already supplies a full pool of workers.
        // Consume its rivers in order without keeping every row alive.
        let twins = iso && spot.boards[self.board].mirrors.is_some();
        if self.inside_deal && !twins {
            let mut rows = Rows::default();
            for i in 0..deals.len() {
                price(i, &mut rows);
                if self.exit.left() {
                    return;
                }
                add(out, i, &rows);
            }
        } else {
            // Bound scratch on all-in flops with wide ranges. A suit twin
            // can still refer to any earlier representative.
            let batch = if twins || deals.len() <= 52 {
                deals.len()
            } else {
                // Keep up to 2 MiB of values per batch. Short ranges can
                // price all runouts without repeated barriers.
                (1 << 18) / out.iter().map(Vec::len).sum::<usize>()
            };
            for start in (0..deals.len()).step_by(batch) {
                let end = (start + batch).min(deals.len());
                let results: Vec<Rows> = (start..end)
                    .into_par_iter()
                    .map(|i| {
                        let mut rows = Rows::default();
                        price(i, &mut rows);
                        rows
                    })
                    .collect();
                if self.exit.left() {
                    return;
                }
                for (i, d) in deals[start..end].iter().enumerate() {
                    let rep = if twins { d.rep } else { i };
                    add(out, start + i, &results[rep]);
                }
            }
        }
        for x in out.iter_mut().flatten() {
            *x /= denom;
        }
    }

    fn equity(self) -> Rows {
        let mut out = Rows::default();
        if self.exit.left() {
            return out;
        }
        self.clear(&mut out);
        let spot = &self.solver.spot;
        if spot.boards[self.board].next.is_empty() {
            eval::pot_rows(spot, self.board, self.reach, self.seats, None, &mut out);
        } else {
            self.deals(None, &mut out);
        }
        out
    }

    fn action(self, idx: usize, p: usize, mut top: Option<&mut Prices>, out: &mut Rows) {
        let solver = self.solver;
        let spot = &solver.spot;
        let node = &spot.tree.nodes[idx];
        let cash = spot.config.tree.icm.is_none();
        let sigma = solver.average(idx, self.board);
        let n = spot.hands[p].len();

        let free = self.br
            && !out[p].is_empty()
            && !solver.locks.contains_key(&solver.lock_id(idx, self.board));
        if free {
            out[p][n..].fill(f64::NEG_INFINITY);
        }
        let mass = (cash && !out[p].is_empty() && top.is_none()).then(|| {
            let mut m = eval::compatible_mass_unchecked(spot, self.board, p, self.reach);
            self.mirror(p, &mut m);
            m
        });
        // Hero's own reach is absent from its counterfactual values.
        // A zero-frequency action therefore still has a price for its actor.
        let visit = |a: usize, next: &mut Vec<f64>, values: &mut Rows| {
            let mut sub = Read {
                splits: self.splits.saturating_sub(1),
                ..self
            };
            if self.seats != 1 << p && node.actions.len() > 1 {
                next.clear();
                let sig = &sigma[a * n..][..n];
                next.extend(
                    self.reach[p]
                        .iter()
                        .zip(sig)
                        .map(|(w, s)| w * f64::from(*s)),
                );
                if next.iter().all(|&x| x == 0.) {
                    sub.seats &= 1 << p;
                }
                sub.reach[p] = next;
            }
            sub.walk(node.actions[a].1, None, values);
        };
        let mut add = |a: usize, values: &mut Rows| {
            if self.exit.left() {
                return;
            }
            for (q, (dst, src)) in out.iter_mut().zip(values).enumerate() {
                if dst.is_empty() {
                    continue;
                }
                if q != p {
                    for (v, x) in dst.iter_mut().zip(src) {
                        *v += *x;
                    }
                    continue;
                }
                // A chip fold has no future receipts.
                if src.is_empty() {
                    src.resize(dst.len(), 0.);
                }
                if let Some(prices) = top.as_deref_mut() {
                    prices.actions.push(std::mem::take(src));
                    continue;
                }
                if let Some(m) = &mass {
                    let cost = spot.tree.nodes[node.actions[a].1].put[p] - node.put[p];
                    for row in src.chunks_exact_mut(n) {
                        for (x, w) in row.iter_mut().zip(m) {
                            *x -= cost * w;
                        }
                    }
                }
                mix(dst, src, &sigma[a * n..][..n], free);
            }
        };
        if self.splits > 0 && node.actions.len() > 1 {
            let mut parts: Vec<_> = (0..node.actions.len())
                .into_par_iter()
                .map(|a| {
                    let mut values = Rows::default();
                    visit(a, &mut vec![], &mut values);
                    values
                })
                .collect();
            for (a, v) in parts.iter_mut().enumerate() {
                add(a, v);
            }
        } else {
            let mut values = Rows::default();
            let mut next = Vec::new();
            for a in 0..node.actions.len() {
                visit(a, &mut next, &mut values);
                if self.exit.left() {
                    return;
                }
                add(a, &mut values);
            }
        }
        if let Some(prices) = top {
            prices.sigma = Some(sigma);
        }
    }

    fn walk(mut self, idx: usize, top: Option<&mut Prices>, out: &mut Rows) {
        let solver = self.solver;
        let spot = &solver.spot;
        let node = &spot.tree.nodes[idx];
        let cash = spot.config.tree.icm.is_none();
        if cash {
            self.seats &= node.live;
        }
        if self.exit.now() || self.seats == 0 {
            *out = Rows::default();
            return;
        }
        if let Kind::Action(_) = node.kind {
            if node.actions.len() == 1 && top.is_none() {
                return self.walk(node.actions[0].1, None, out);
            }
        }
        self.clear(out);
        match node.kind {
            Kind::Fold | Kind::Showdown => {
                if cash {
                    eval::pot_rows(spot, self.board, self.reach, self.seats, Some(idx), out);
                }
                for (p, row) in out.iter_mut().enumerate() {
                    if row.is_empty() {
                        continue;
                    }
                    let n = spot.hands[p].len();
                    if !cash {
                        eval::terminal_cfv_unchecked(
                            spot,
                            idx,
                            self.board,
                            p,
                            self.reach,
                            &mut row[..n],
                        );
                    }
                    if self.br {
                        row.copy_within(..n, n);
                    }
                }
            }
            Kind::Chance(child) => self.deals(Some(child), out),
            Kind::Action(p) => self.action(idx, p, top, out),
        }
        for (p, row) in out.iter_mut().enumerate() {
            self.mirror(p, row);
        }
    }
}

impl Mw4Solver {
    fn line(&self, path: &[PathStep]) -> Result<Line, String> {
        self.follow(path, true)
    }

    // Looking up a lock only needs the public node and board. Avoid
    // cloning the four ranges or decoding every intervening strategy.
    fn follow(&self, path: &[PathStep], track_reach: bool) -> Result<Line, String> {
        let spot = &self.spot;
        let mut line = Line {
            idx: 0,
            board: 0,
            rivals: 0,
            reach: if track_reach {
                spot.weights.clone()
            } else {
                Default::default()
            },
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
                    if track_reach {
                        let sigma = self.average(line.idx, line.board);
                        let start = *index * line.reach[p].len();
                        for (w, x) in line.reach[p].iter_mut().zip(&sigma[start..]) {
                            *w *= f64::from(*x);
                        }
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

    fn prices(&self, l: &Line, br: Option<usize>, exit: &Exit<'_>) -> ([Prices; NP], Rows) {
        let spot = &self.spot;
        let node = &spot.tree.nodes[l.idx];
        let prizes = spot.config.tree.icm.is_some();
        let seats = br.map_or(node.live, |p| 1 << p);
        let read = Read {
            solver: self,
            exit,
            board: l.board,
            reach: l.weights(),
            seats,
            br: br.is_some(),
            splits: rayon::current_num_threads().ilog2() + 4,
            inside_deal: false,
        };
        let mut prices: [Prices; NP] = Default::default();
        let top = match node.kind {
            Kind::Action(p) if seats & (1 << p) != 0 => Some(&mut prices[p]),
            _ => None,
        };
        let mut values = Rows::default();
        let visit = || read.walk(l.idx, top, &mut values);
        let equity = if br.is_some() {
            visit();
            Rows::default()
        } else if node.street == 2 && matches!(node.kind, Kind::Fold | Kind::Showdown) {
            visit();
            read.equity()
        } else {
            rayon::join(visit, || read.equity()).1
        };
        for (p, (v, rows)) in prices.iter_mut().zip(values).enumerate() {
            if exit.left() || br.is_some_and(|q| p != q) {
                continue;
            }
            v.valid = eval::compatible_mass_unchecked(spot, l.board, p, l.weights());
            let nh = v.valid.len();
            v.rows = rows;
            if seats & (1 << p) == 0 {
                continue;
            }
            let Some(sigma) = &v.sigma else {
                // In Exploit the selected player may already have folded.
                if v.rows.is_empty() {
                    v.rows.resize(2 * nh, 0.);
                }
                if prizes {
                    from_giving_up(&mut v.rows, &self.fold_row(l, p, &v.valid));
                } else {
                    // The zero shift at a non-acting seat also clears -0.
                    for x in &mut v.rows {
                        *x += 0.;
                    }
                }
                continue;
            };
            // At the selected decision Browse charges the actual (unmirrored)
            // mass, or the value of the fold *before* mixing the actions.
            if prizes {
                let fold = node.actions.iter().position(|(a, _)| *a == Action::Fold);
                let zero = match fold {
                    Some(a) => v.actions[a][..nh].to_vec(),
                    None => self.fold_row(l, p, &v.valid),
                };
                for action in &mut v.actions {
                    from_giving_up(action, &zero);
                }
            } else {
                for (action, &(_, child)) in v.actions.iter_mut().zip(&node.actions) {
                    let shift = node.put[p] - spot.tree.nodes[child].put[p];
                    for row in action.chunks_exact_mut(nh) {
                        for (x, w) in row.iter_mut().zip(&v.valid) {
                            *x += shift * w;
                        }
                    }
                }
            }
            let free = br.is_some() && !self.locks.contains_key(&self.lock_id(l.idx, l.board));
            for (a, s) in v.actions.iter().zip(sigma.chunks_exact(nh)) {
                mix(&mut v.rows, a, s, free);
            }
        }
        (prices, equity)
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
        let l = self.follow(path, false)?;
        let lock = self.locks.get(&self.lock_id(l.idx, l.board));
        Ok(lock.map(Vec::as_slice))
    }

    pub fn node_view(&self, path: &[PathStep]) -> Result<Mw4NodeView, String> {
        Ok(self.node_view_until(path, &|| false)?.unwrap())
    }

    /// `node_view`, or None when `quit` said so before it was done. Polls
    /// `quit` at decisions as well as chance deals (including rivers). Early
    /// on a flop it prices the whole tree, which can take as long as a round.
    pub fn node_view_until(
        &self,
        path: &[PathStep],
        quit: &(dyn Fn() -> bool + Sync),
    ) -> Result<Option<Mw4NodeView>, String> {
        let exit = Exit::when(quit);
        let l = self.line(path)?;
        if exit.now() {
            return Ok(None);
        }
        let spot = &self.spot;
        let b = &spot.boards[l.board];
        let node = &spot.tree.nodes[l.idx];
        let (node_type, player, actions, locked) = self.describe(&l);
        let live = std::array::from_fn(|i| node.live & (1 << i) != 0);
        let (prices, equity) = self.prices(&l, None, &exit);
        if exit.now() {
            return Ok(None);
        }
        let players = std::array::from_fn(|p| {
            let v = &prices[p];
            let nh = v.valid.len();
            let eq = &equity[p];
            let sigma = &v.sigma;
            let hands = spot.hands[p]
                .iter()
                .enumerate()
                .map(|(i, h)| HandView {
                    c1: h.c1,
                    c2: h.c2,
                    combo: combo(h.c1, h.c2),
                    weight: h.weight,
                    reach: l.reach[p][i] as f32,
                    valid: v.valid[i] as f32,
                    eq: (live[p] && v.valid[i] > 0.0).then(|| (eq[i] / v.valid[i]) as f32),
                    ev: live[p].then(|| v.get(&v.rows, i, false)).flatten(),
                    strategy: sigma
                        .as_ref()
                        .map(|s| s[i..].iter().step_by(nh).copied().collect()),
                    evs: sigma
                        .as_ref()
                        .map(|_| v.actions.iter().map(|a| v.get(a, i, false)).collect()),
                })
                .collect();
            PlayerView { hands }
        });
        Ok(Some(Mw4NodeView {
            node_type,
            player,
            actions,
            live,
            locked,
            players,
            street: node.street,
            pot: node.put.iter().sum(),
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
        if exit.now() {
            return Ok(None);
        }
        let (prices, _) = self.prices(&l, Some(p), &exit);
        let v = &prices[p];
        if exit.now() {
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
                let br_strategy = v.sigma.as_ref().map(|sigma| {
                    if locked {
                        return sigma[i..].iter().step_by(nh).copied().collect();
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
                    combo: combo(h.c1, h.c2),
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
        let l = self.follow(path, matches!(mode, LockMode::Range { .. }))?;
        let node = &self.spot.tree.nodes[l.idx];
        let Kind::Action(p) = node.kind else {
            return Err("expected a decision".into());
        };
        let (na, nh) = (node.actions.len(), self.spot.hands[p].len());
        let sigma = match mode {
            LockMode::Freeze => self.solved(l.idx, l.board),
            LockMode::Hands { edits } => {
                let mut sigma = self.average(l.idx, l.board);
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
                sigma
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
                let mut sigma = self.solved(l.idx, l.board);
                range_lock(&mut sigma, &weights, &target);
                sigma
            }
            LockMode::Fit { .. } => {
                return Err("four-player locks support Freeze, Range and Hands".into())
            }
        };
        self.set_use_isomorphism(false)?;
        self.locks
            .insert(self.lock_id(l.idx, l.board), sigma.to_vec());
        Ok(())
    }

    pub fn unlock_node(&mut self, path: &[PathStep]) -> Result<bool, String> {
        let l = self.follow(path, false)?;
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
