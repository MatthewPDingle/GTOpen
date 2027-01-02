//! Best-response and average-strategy traversals: exploitability measurement
//! and EV evaluation under the current average strategy profile.

use std::{collections::HashMap, sync::Mutex};

use crate::{
    cfr::Solver,
    game::{sweep_buckets, Dealt},
    river::River,
    scratch::Buf,
    tree::{Node, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, SENTINEL},
};

/// A best reply written down: for each of the player's decision nodes the
/// best-response traversal visited, the action every hand takes there. Fixed
/// like this, the reply's value is linear in the opponent's reach again, so
/// it can be evaluated against one piece of the opponent's range at a time
/// (`Solver::traverse_reply`). Nodes the traversal did not decide at (locked
/// nodes, nodes no opponent hand reaches) are not in it.
#[derive(Default)]
pub struct ReplyPolicy {
    nodes: HashMap<u32, Box<[u8]>>,
}

impl ReplyPolicy {
    /// Decision nodes written down.
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    /// The action every hand takes at `node`, if it is in here.
    pub(crate) fn at(&self, node: u32) -> Option<&[u8]> {
        self.nodes.get(&node).map(|picked| &picked[..])
    }
}

/// A hand of the player on its way down `traverse_reply_against`.
#[derive(Clone, Copy)]
struct Carried {
    /// Row of the output its numbers go to.
    row: u32,
    /// The hand's index here: under a suit twin's branch it goes by the name
    /// the swap gives it.
    hand: u32,
    /// How much of the hand comes this way (chance and mixed play so far).
    x: f32,
    /// Its strength once all five board cards are out, else `OFF_BOARD`.
    stren: u32,
}

/// No strength: the board is not complete, or the hand holds one of its cards.
const OFF_BOARD: u32 = u32::MAX;

/// The ways a pot can end for a hand, in the order `Ends` lists them.
pub const ENDS: usize = 5;
/// It is shown down and the hand wins it.
pub const END_WINS: usize = 0;
/// The opponent folds.
pub const END_TAKES: usize = 1;
/// It is shown down and split.
pub const END_SPLITS: usize = 2;
/// The hand folds.
pub const END_FOLDS: usize = 3;
/// It is shown down and the hand loses it.
pub const END_LOSES: usize = 4;

/// One hand against one hand of the opponent's, by how the pot ends: per
/// ending how often it ends so and what that adds to the hand's value, both
/// times the opponent hand's reach. The second numbers add up to what
/// `traverse_reply_against` gives; the first to the reach times the chance
/// that the two hands meet, whatever the line.
pub type Ends = [[f64; 2]; ENDS];

/// What `against_into` keeps of a pot's end. `r`: the opponent hand's reach
/// there, `x`: how much of the hand comes this way, `pay`: `x` times what
/// the hand is paid.
trait Tally: Copy {
    fn add(&mut self, end: usize, r: f64, x: f64, pay: f64);
}
impl Tally for f64 {
    #[inline(always)]
    fn add(&mut self, _: usize, r: f64, _: f64, pay: f64) {
        *self += r * pay;
    }
}
impl Tally for Ends {
    #[inline(always)]
    fn add(&mut self, end: usize, r: f64, x: f64, pay: f64) {
        let e = &mut self[end];
        e[0] += r * x;
        e[1] += r * pay;
    }
}

/// Give every carried hand its strength on a complete board.
fn rank_on(eval: &crate::game::RiverBoardEval, p: usize, nh: usize, carried: &mut [Carried]) {
    let mut stren = vec![OFF_BOARD; nh];
    for &(s, i) in &eval.sorted[p] {
        stren[i as usize] = s;
    }
    for e in carried {
        e.stren = stren[e.hand as usize];
    }
}

/// The policy while a (parallel) best-response traversal fills it in.
type Recorder = Mutex<HashMap<u32, Box<[u8]>>>;

impl Solver {
    /// Counterfactual values for player `p` when `p` plays a best response
    /// and the opponent plays the average strategy.
    pub fn traverse_br(&self, node_idx: u32, p: usize, reach_o: &[f32], dealt: Dealt) -> Vec<f32> {
        self.traverse_br_view(node_idx, p, reach_o, dealt, false)
    }

    /// `traverse_br` under a lock view: `free` = the free villain's view
    /// under "trust the read" (profile locks do not bind; see `rnr.rs`).
    pub fn traverse_br_view(
        &self,
        node_idx: u32,
        p: usize,
        reach_o: &[f32],
        dealt: Dealt,
        free: bool,
    ) -> Vec<f32> {
        let mut out = vec![0f32; self.spot.hands[p].len()];
        self.sweep_at(node_idx)
            .run(|| self.br_into(node_idx, p, reach_o, dealt, free, None, &mut out));
        out
    }

    /// The best reply of `p` from each of `roots` on (opponent reach per
    /// root in `reaches`, the opponent playing the average strategy), written
    /// down as a `ReplyPolicy`.
    pub fn best_reply_policy(
        &self,
        roots: &[u32],
        p: usize,
        reaches: &[&[f32]],
        dealt: Dealt,
    ) -> ReplyPolicy {
        let rec = Recorder::default();
        let mut out = vec![0f32; self.spot.hands[p].len()];
        for (&root, reach_o) in roots.iter().zip(reaches) {
            out.fill(0.0);
            self.br_into(root, p, reach_o, dealt, false, Some(&rec), &mut out);
        }
        ReplyPolicy {
            nodes: rec.into_inner().unwrap_or_else(|e| e.into_inner()),
        }
    }

    /// Counterfactual values for `p` when `p` follows `policy` (and the
    /// average strategy at any of its nodes the policy does not hold) and
    /// the opponent plays the average strategy. Linear in `reach_o`.
    pub fn traverse_reply(
        &self,
        node_idx: u32,
        p: usize,
        reach_o: &[f32],
        dealt: Dealt,
        policy: &ReplyPolicy,
    ) -> Vec<f32> {
        let mut out = vec![0f32; self.spot.hands[p].len()];
        self.avg_into(node_idx, p, reach_o, dealt, false, Some(policy), &mut out);
        out
    }

    /// `traverse_reply` turned round: what each of the hands `hands` of `p`
    /// earns against EACH hand of the opponent, already times that hand's
    /// reach. One row of `nh_o` numbers per listed hand, kept in f64: a row
    /// adds up thousands of wins and losses that mostly cancel. For an opponent
    /// reach `r` that the suit swaps fixing `dealt` leave as it is, and any
    /// set `J` of opponent hands those swaps map onto itself (`r_J`: `r`
    /// with every other hand at zero),
    ///
    /// `Σ_{j in J} row_n[j]  =  traverse_reply(.., r_J, ..)[hands[n]]`
    ///
    /// so one walk gives what `traverse_reply` needs one walk per piece of
    /// the opponent's range for. It is far less work, too. A hand of `p`
    /// takes ONE action at each decision the policy holds, so a hand is
    /// only carried down that action, where a walk for the whole of `p`'s
    /// range against one opponent hand visits every node for every hand.
    /// And the opponent's side (its strategy at a node, its reach below it)
    /// is worked out once per node for all the listed hands together. The
    /// opponent's reach is carried down whole, and where none of it gets to
    /// nothing is walked, as in `traverse_reply`.
    pub fn traverse_reply_against(
        &self,
        node_idx: u32,
        p: usize,
        hands: &[u32],
        reach_o: &[f32],
        dealt: Dealt,
        policy: &ReplyPolicy,
    ) -> Vec<f64> {
        self.tally_against(node_idx, p, hands, reach_o, dealt, policy, 0f64)
    }

    /// `traverse_reply_against` with every number split by how the pot ends
    /// (`Ends`): whether the hand wins at showdown, sees the opponent fold,
    /// splits, folds itself or loses at showdown, how often and for how much.
    /// The same walk; it costs more only where pots end.
    pub fn traverse_ends_against(
        &self,
        node_idx: u32,
        p: usize,
        hands: &[u32],
        reach_o: &[f32],
        dealt: Dealt,
        policy: &ReplyPolicy,
    ) -> Vec<Ends> {
        let none = [[0f64; 2]; ENDS];
        self.tally_against(node_idx, p, hands, reach_o, dealt, policy, none)
    }

    #[allow(clippy::too_many_arguments)]
    fn tally_against<T: Tally>(
        &self,
        node_idx: u32,
        p: usize,
        hands: &[u32],
        reach_o: &[f32],
        dealt: Dealt,
        policy: &ReplyPolicy,
        none: T,
    ) -> Vec<T> {
        let spot = &*self.spot;
        let mut out = vec![none; hands.len() * spot.hands[1 - p].len()];
        let mut carried: Vec<Carried> = hands
            .iter()
            .enumerate()
            .map(|(row, &hand)| Carried {
                row: row as u32,
                hand,
                x: 1.0,
                stren: OFF_BOARD,
            })
            .collect();
        if spot.board.len() + dealt.len as usize == 5 {
            rank_on(spot.river.get(&dealt), p, spot.hands[p].len(), &mut carried);
        }
        self.against_into(
            node_idx, p, &carried, reach_o, dealt, false, policy, &mut out,
        );
        out
    }

    /// The walk of `traverse_reply_against`. ADDS to `out` (a row per listed
    /// hand); every kind of node only ever adds, so one buffer serves the
    /// whole walk.
    #[allow(clippy::too_many_arguments)]
    fn against_into<T: Tally>(
        &self,
        node_idx: u32,
        p: usize,
        w: &[Carried],
        reach_o: &[f32],
        dealt: Dealt,
        free: bool,
        policy: &ReplyPolicy,
        out: &mut [T],
    ) {
        if w.is_empty() || reach_o.iter().all(|&r| r <= 0.0) {
            return;
        }
        let node = &self.spot.tree.nodes[node_idx as usize];
        let spot = &*self.spot;
        let o = 1 - p;
        let (hands_p, hands_o) = (&spot.hands[p], &spot.hands[o]);
        let nh_o = hands_o.len();
        // the seven-deuce prize goes with the two hands
        let prize_of = |i: u32, j: usize, winner: usize| -> f64 {
            (spot.prize.as_ref()).map_or(0.0, |z| z.pair(p, i as usize, j, winner))
        };
        match node.kind {
            KIND_TERM_FOLD => {
                // fold_cfv seen from the other side: against every opponent
                // hand it shares no card with, the hand gets `amount`
                let amount = spot.fold_payoff(node_idx, node, p);
                let end = if node.player as usize == p {
                    END_FOLDS
                } else {
                    END_TAKES
                };
                let winner = 1 - node.player as usize;
                for e in w {
                    let mask = hands_p[e.hand as usize].mask;
                    let (x, pay) = (e.x as f64, e.x as f64 * amount as f64);
                    let row = &mut out[e.row as usize * nh_o..(e.row as usize + 1) * nh_o];
                    for (j, ((v, &r), h)) in row.iter_mut().zip(reach_o).zip(hands_o).enumerate() {
                        if h.mask & mask == 0 {
                            let more = prize_of(e.hand, j, winner);
                            v.add(end, r as f64, x, pay + x * more);
                        }
                    }
                }
            }
            KIND_TERM_SHOWDOWN => {
                let (t_win, t_lose, t_tie) = spot.showdown_payoffs(node_idx, node, p);
                // the opponent's hands from weakest to strongest: the ones
                // below the hand pay it, the ones above are paid
                let theirs = &spot.river.get(&dealt).sorted[o];
                for e in w {
                    // a hand that holds a board card earns nothing here
                    if e.stren == OFF_BOARD {
                        continue;
                    }
                    let mask = hands_p[e.hand as usize].mask;
                    let row = &mut out[e.row as usize * nh_o..(e.row as usize + 1) * nh_o];
                    let lo = theirs.partition_point(|t| t.0 < e.stren);
                    let hi = lo + theirs[lo..].partition_point(|t| t.0 == e.stren);
                    let x = e.x as f64;
                    for (part, end, pay, winner) in [
                        (&theirs[..lo], END_WINS, x * t_win as f64, Some(p)),
                        (&theirs[lo..hi], END_SPLITS, x * t_tie as f64, None),
                        (&theirs[hi..], END_LOSES, x * t_lose as f64, Some(o)),
                    ] {
                        for &(_, j) in part {
                            let j = j as usize;
                            if hands_o[j].mask & mask == 0 {
                                let more = winner.map_or(0.0, |w| prize_of(e.hand, j, w));
                                row[j].add(end, reach_o[j] as f64, x, pay + x * more);
                            }
                        }
                    }
                }
            }
            KIND_CHANCE => {
                // The cards and their suit twins, exactly as `chance_node`
                // groups them: a twin card's branch is its representative's
                // with the hands renamed, so a hand goes down the
                // representative's branch under its new name.
                let inv = 1.0 / (46 - node.street as i32) as f32;
                let first = node.children_start as usize;
                let valid = if self.use_isomorphism && spot.suit_perms.len() > 1 {
                    spot.perms_fixing(&dealt)
                } else {
                    Vec::new()
                };
                let last_card = spot.board.len() + dealt.len as usize == 4;
                let mut below: [Vec<Carried>; 52] = std::array::from_fn(|_| Vec::new());
                for c in 0..52u8 {
                    if spot.tree.children[first + c as usize] == SENTINEL || dealt.contains(c) {
                        continue;
                    }
                    let (mut rep, mut k_rep) = (c, 0usize);
                    for &k in &valid {
                        let pc = crate::cards::permute_card(c, &spot.suit_perms[k]);
                        if pc < rep {
                            rep = pc;
                            k_rep = k;
                        }
                    }
                    let cm = 1u64 << c;
                    let list = &mut below[rep as usize];
                    for e in w {
                        if hands_p[e.hand as usize].mask & cm != 0 {
                            continue;
                        }
                        let hand = if rep == c {
                            e.hand
                        } else {
                            spot.hand_perm[p][k_rep][e.hand as usize] as u32
                        };
                        list.push(Carried {
                            row: e.row,
                            hand,
                            x: e.x * inv,
                            stren: OFF_BOARD,
                        });
                    }
                }
                let mut ro = Buf::for_overwrite(nh_o);
                for (c, list) in below.iter_mut().enumerate() {
                    if list.is_empty() {
                        continue;
                    }
                    if !valid.is_empty() {
                        // twins that came to the same name go down as one
                        list.sort_unstable_by_key(|e| (e.row, e.hand));
                        list.dedup_by(|b, a| {
                            let same = a.row == b.row && a.hand == b.hand;
                            if same {
                                a.x += b.x;
                            }
                            same
                        });
                    }
                    let cm = 1u64 << c;
                    for (j, h) in hands_o.iter().enumerate() {
                        ro[j] = if h.mask & cm != 0 { 0.0 } else { reach_o[j] };
                    }
                    let next = dealt.push(c as u8);
                    if last_card {
                        rank_on(spot.river.get(&next), p, hands_p.len(), list);
                    }
                    let child = spot.tree.children[first + c];
                    self.against_into(child, p, list, &ro, next, free, policy, out);
                }
            }
            KIND_ACTION => {
                let na = node.num_children as usize;
                let first = node.children_start as usize;
                if na == 1 && self.lock_view(node_idx, free).is_none() {
                    let child = spot.tree.children[first];
                    self.against_into(child, p, w, reach_o, dealt, free, policy, out);
                    return;
                }
                if node.player as usize == p {
                    let mut wa: Vec<Carried> = Vec::with_capacity(w.len());
                    if let Some(picked) = policy.nodes.get(&node_idx) {
                        // each hand goes down its one written-down action
                        for a in 0..na {
                            wa.clear();
                            wa.extend(w.iter().filter(|e| picked[e.hand as usize] as usize == a));
                            let child = spot.tree.children[first + a];
                            self.against_into(child, p, &wa, reach_o, dealt, free, policy, out);
                        }
                        return;
                    }
                    let nh = hands_p.len();
                    let mut sigma = Buf::for_overwrite(na * nh);
                    self.average_strategy_view(node_idx, node, &mut sigma, free);
                    for a in 0..na {
                        wa.clear();
                        for e in w {
                            let x = e.x * sigma[a * nh + e.hand as usize];
                            if x != 0.0 {
                                wa.push(Carried { x, ..*e });
                            }
                        }
                        let child = spot.tree.children[first + a];
                        self.against_into(child, p, &wa, reach_o, dealt, free, policy, out);
                    }
                } else {
                    let mut sigma = Buf::for_overwrite(na * nh_o);
                    self.average_strategy_view(node_idx, node, &mut sigma, free);
                    let mut reach_buf = Buf::for_overwrite(nh_o);
                    for a in 0..na {
                        let sig = &sigma[a * nh_o..(a + 1) * nh_o];
                        for j in 0..nh_o {
                            reach_buf[j] = reach_o[j] * sig[j];
                        }
                        let child = spot.tree.children[first + a];
                        self.against_into(child, p, w, &reach_buf, dealt, free, policy, out);
                    }
                }
            }
            _ => unreachable!(),
        }
    }

    /// Best-response traversal writing into `out` (must be zeroed on entry).
    /// With `rec`, the action each hand picks at each of `p`'s free decision
    /// nodes is written down.
    #[allow(clippy::too_many_arguments)]
    fn br_into(
        &self,
        node_idx: u32,
        p: usize,
        reach_o: &[f32],
        dealt: Dealt,
        free: bool,
        rec: Option<&Recorder>,
        out: &mut [f32],
    ) {
        // Exact for this read-only traversal: zero opponent reach gives zero CFVs.
        if reach_o.iter().all(|&r| r <= 0.0) {
            return;
        }
        let node = &self.spot.tree.nodes[node_idx as usize];
        let spot = &*self.spot;
        let nh = spot.hands[p].len();
        match node.kind {
            KIND_TERM_FOLD => {
                spot.fold_values(node_idx, node, p, reach_o, out);
            }
            KIND_TERM_SHOWDOWN => {
                spot.showdown_values(node_idx, node, &dealt, p, reach_o, out);
            }
            KIND_CHANCE => {
                self.chance_node(node, p, &[], reach_o, dealt, out, |s, c, _rp, ro, d, o| {
                    s.br_into(c, p, ro, d, free, rec, o)
                });
            }
            KIND_ACTION if self.river_at_once(node_idx) => {
                let way = self.way(node_idx, p, reach_o, false, |at, node, sigma| {
                    self.average_strategy_view(at, node, sigma, free)
                });
                self.river_br(node_idx, p, &way.pays(spot, p, &dealt), free, rec, out);
            }
            KIND_ACTION => {
                let na = node.num_children as usize;
                if na == 1
                    && self.lock_view(node_idx, free).is_none()
                    && (self.fits.is_empty() || !self.fits.contains_key(&node_idx))
                {
                    let child = spot.tree.children[node.children_start as usize];
                    self.br_into(child, p, reach_o, dealt, free, rec, out);
                    return;
                }
                if node.player as usize == p {
                    self.best_at(node_idx, p, free, rec, out, |child, vals| {
                        vals.fill(0.0);
                        self.br_into(child, p, reach_o, dealt, free, rec, vals)
                    });
                } else {
                    let o_pl = 1 - p;
                    let nh_o = spot.hands[o_pl].len();
                    let mut sigma = Buf::for_overwrite(na * nh_o);
                    self.average_strategy_view(node_idx, node, &mut sigma, free);
                    let mut reach_buf = Buf::for_overwrite(nh_o);
                    let mut vals = Buf::for_overwrite(nh);
                    for a in 0..na {
                        let sig = &sigma[a * nh_o..(a + 1) * nh_o];
                        for j in 0..nh_o {
                            reach_buf[j] = reach_o[j] * sig[j];
                        }
                        let child = spot.tree.children[node.children_start as usize + a];
                        vals.fill(0.0);
                        self.br_into(child, p, &reach_buf, dealt, free, rec, &mut vals);
                        for i in 0..nh {
                            out[i] += vals[i];
                        }
                    }
                }
            }
            _ => unreachable!(),
        }
    }

    /// `br_into` below a decision on the river, whose endings are worked out.
    /// `out` is written over.
    pub(crate) fn river_br(
        &self,
        node_idx: u32,
        p: usize,
        river: &River,
        free: bool,
        rec: Option<&Recorder>,
        out: &mut [f32],
    ) {
        let node = &self.spot.tree.nodes[node_idx as usize];
        if node.kind != KIND_ACTION {
            river.ending(out);
        } else if node.player as usize == p {
            self.best_at(node_idx, p, free, rec, out, |child, vals| {
                self.river_br(child, p, river, free, rec, vals)
            });
        } else {
            river.theirs(self.spot.tree.children_of(node), out, |child, out| {
                self.river_br(child, p, river, free, rec, out)
            });
        }
    }

    /// A decision of the best responder `p`: every hand takes the action worth
    /// the most to it. `below` writes down what one is worth, `out` is written
    /// over.
    pub(crate) fn best_at(
        &self,
        node_idx: u32,
        p: usize,
        free: bool,
        rec: Option<&Recorder>,
        out: &mut [f32],
        mut below: impl FnMut(u32, &mut [f32]),
    ) {
        let node = &self.spot.tree.nodes[node_idx as usize];
        let nh = self.spot.hands[p].len();
        // Locked nodes are constraints: the best responder cannot deviate
        // there. A running fit is the lock it will become: its average
        // strategy, fixed for the best responder.
        if self.lock_view(node_idx, free).is_some() {
            return self.average_at(node_idx, p, free, out, below);
        }
        if !self.fits.is_empty() && self.fits.contains_key(&node_idx) {
            let mut sigma = Buf::for_overwrite(node.num_children as usize * nh);
            self.solved_strategy_into(node, &mut sigma);
            return self.mixed_at(node, &sigma, out, below);
        }
        let mut vals = Buf::for_overwrite(nh);
        let mut picked = rec.map(|_| vec![0u8; nh].into_boxed_slice());
        for (a, &child) in self.spot.tree.children_of(node).iter().enumerate() {
            if a == 0 {
                below(child, out);
                continue;
            }
            below(child, &mut vals);
            for i in 0..nh {
                if vals[i] > out[i] {
                    out[i] = vals[i];
                    if let Some(pk) = picked.as_mut() {
                        pk[i] = a as u8;
                    }
                }
            }
        }
        if let (Some(rec), Some(pk)) = (rec, picked) {
            rec.lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(node_idx, pk);
        }
    }

    /// A decision of `p`'s where the hands play the average strategy, or the
    /// lock there. `below` and `out` as in `best_at`.
    pub(crate) fn average_at(
        &self,
        node_idx: u32,
        p: usize,
        free: bool,
        out: &mut [f32],
        below: impl FnMut(u32, &mut [f32]),
    ) {
        let node = &self.spot.tree.nodes[node_idx as usize];
        let nh = self.spot.hands[p].len();
        let mut sigma = Buf::for_overwrite(node.num_children as usize * nh);
        self.average_strategy_view(node_idx, node, &mut sigma, free);
        self.mixed_at(node, &sigma, out, below);
    }

    /// A decision where the hands play `sigma`.
    fn mixed_at(
        &self,
        node: &Node,
        sigma: &[f32],
        out: &mut [f32],
        mut below: impl FnMut(u32, &mut [f32]),
    ) {
        let children = self.spot.tree.children_of(node);
        let mut vals = Buf::for_overwrite(out.len());
        out.fill(0.0);
        for (&child, sigma) in children.iter().zip(sigma.chunks(out.len())) {
            below(child, &mut vals);
            for ((out, sigma), val) in out.iter_mut().zip(sigma).zip(&*vals) {
                *out += sigma * val;
            }
        }
    }

    /// Counterfactual values for player `p` when BOTH players play the
    /// average strategy.
    pub fn traverse_avg(&self, node_idx: u32, p: usize, reach_o: &[f32], dealt: Dealt) -> Vec<f32> {
        self.traverse_avg_view(node_idx, p, reach_o, dealt, false)
    }

    /// `traverse_avg` under a lock view (see `traverse_br_view`).
    pub fn traverse_avg_view(
        &self,
        node_idx: u32,
        p: usize,
        reach_o: &[f32],
        dealt: Dealt,
        free: bool,
    ) -> Vec<f32> {
        let mut out = vec![0f32; self.spot.hands[p].len()];
        self.sweep_at(node_idx)
            .run(|| self.avg_into(node_idx, p, reach_o, dealt, free, None, &mut out));
        out
    }

    /// Average-strategy traversal writing into `out` (must be zeroed on entry).
    /// With `policy`, `p` plays it at the nodes it holds.
    #[allow(clippy::too_many_arguments)]
    fn avg_into(
        &self,
        node_idx: u32,
        p: usize,
        reach_o: &[f32],
        dealt: Dealt,
        free: bool,
        policy: Option<&ReplyPolicy>,
        out: &mut [f32],
    ) {
        // Exact for this read-only traversal: zero opponent reach gives zero CFVs.
        if reach_o.iter().all(|&r| r <= 0.0) {
            return;
        }
        let node = &self.spot.tree.nodes[node_idx as usize];
        let spot = &*self.spot;
        let nh = spot.hands[p].len();
        match node.kind {
            KIND_TERM_FOLD => {
                spot.fold_values(node_idx, node, p, reach_o, out);
            }
            KIND_TERM_SHOWDOWN => {
                spot.showdown_values(node_idx, node, &dealt, p, reach_o, out);
            }
            KIND_CHANCE => {
                self.chance_node(node, p, &[], reach_o, dealt, out, |s, c, _rp, ro, d, o| {
                    s.avg_into(c, p, ro, d, free, policy, o)
                });
            }
            // (a reply leaves out actions nobody takes: its endings come in
            // another order)
            KIND_ACTION if policy.is_none() && self.river_at_once(node_idx) => {
                let way = self.way(node_idx, p, reach_o, false, |at, node, sigma| {
                    self.average_strategy_view(at, node, sigma, free)
                });
                self.river_avg(node_idx, p, &way.pays(spot, p, &dealt), free, out);
            }
            KIND_ACTION => {
                let na = node.num_children as usize;
                if na == 1 && self.lock_view(node_idx, free).is_none() {
                    let child = spot.tree.children[node.children_start as usize];
                    self.avg_into(child, p, reach_o, dealt, free, policy, out);
                    return;
                }
                if node.player as usize == p {
                    if let Some(picked) = policy.and_then(|pol| pol.nodes.get(&node_idx)) {
                        let mut vals = Buf::for_overwrite(nh);
                        // every hand takes its one written-down action; an
                        // action no hand takes is not walked
                        for a in 0..na {
                            if !picked.iter().any(|&x| x as usize == a) {
                                continue;
                            }
                            let child = spot.tree.children[node.children_start as usize + a];
                            vals.fill(0.0);
                            self.avg_into(child, p, reach_o, dealt, free, policy, &mut vals);
                            for i in 0..nh {
                                if picked[i] as usize == a {
                                    out[i] = vals[i];
                                }
                            }
                        }
                        return;
                    }
                    self.average_at(node_idx, p, free, out, |child, vals| {
                        vals.fill(0.0);
                        self.avg_into(child, p, reach_o, dealt, free, policy, vals)
                    });
                } else {
                    let o_pl = 1 - p;
                    let nh_o = spot.hands[o_pl].len();
                    let mut sigma = Buf::for_overwrite(na * nh_o);
                    self.average_strategy_view(node_idx, node, &mut sigma, free);
                    let mut reach_buf = Buf::for_overwrite(nh_o);
                    let mut vals = Buf::for_overwrite(nh);
                    for a in 0..na {
                        let sig = &sigma[a * nh_o..(a + 1) * nh_o];
                        for j in 0..nh_o {
                            reach_buf[j] = reach_o[j] * sig[j];
                        }
                        let child = spot.tree.children[node.children_start as usize + a];
                        vals.fill(0.0);
                        self.avg_into(child, p, &reach_buf, dealt, free, policy, &mut vals);
                        for i in 0..nh {
                            out[i] += vals[i];
                        }
                    }
                }
            }
            _ => unreachable!(),
        }
    }

    /// `avg_into` below a decision on the river, whose endings are worked out.
    /// `out` is written over.
    pub(crate) fn river_avg(
        &self,
        node_idx: u32,
        p: usize,
        river: &River,
        free: bool,
        out: &mut [f32],
    ) {
        let node = &self.spot.tree.nodes[node_idx as usize];
        if node.kind != KIND_ACTION {
            river.ending(out);
        } else if node.player as usize == p {
            self.average_at(node_idx, p, free, out, |child, vals| {
                self.river_avg(child, p, river, free, vals)
            });
        } else {
            river.theirs(self.spot.tree.children_of(node), out, |child, out| {
                self.river_avg(child, p, river, free, out)
            });
        }
    }

    /// Sum over compatible (i, j) pairs of w_p[i] * w_o[j]: the normalization
    /// constant for converting reach-weighted values to per-hand averages.
    pub fn pair_weight_sum(&self) -> f64 {
        let spot = &*self.spot;
        let hands0 = &spot.hands[0];
        let hands1 = &spot.hands[1];
        let mut t = 0f64;
        let mut s = [0f64; 52];
        for h in hands1.iter() {
            let r = h.weight as f64;
            t += r;
            s[h.c1 as usize] += r;
            s[h.c2 as usize] += r;
        }
        let mut total = 0f64;
        for (i, h) in hands0.iter().enumerate() {
            let same = spot.same_combo[0][i];
            let same_r = if same != SENTINEL {
                hands1[same as usize].weight as f64
            } else {
                0.0
            };
            let valid = t - s[h.c1 as usize] - s[h.c2 as usize] + same_r;
            total += h.weight as f64 * valid;
        }
        total
    }

    /// Exploitability of the current average strategy profile, in chips
    /// (average of both players' best-response gains).
    pub fn exploitability(&self) -> f64 {
        self.sweep_at(0).run(|| self.exploitability_inner())
    }

    fn exploitability_inner(&self) -> f64 {
        if let Some(r) = self.rnr_active() {
            // "trust the read": convergence of the trust game (rnr.rs)
            return self.rnr_exploitability(&r);
        }
        let spot = &*self.spot;
        let denom = self.pair_weight_sum();
        if denom <= 0.0 {
            return f64::NAN;
        }
        let mut br = [0f64; 2];
        for p in 0..2 {
            let cfv = self.traverse_br(0, p, &spot.weights[1 - p], Dealt::default());
            br[p] = spot.weights[p]
                .iter()
                .zip(cfv.iter())
                .map(|(&w, &v)| w as f64 * v as f64)
                .sum::<f64>()
                / denom;
        }
        if spot.tree.config.general_sum() {
            // With rake the game is not zero-sum: compare against actual EVs.
            let mut v = [0f64; 2];
            for p in 0..2 {
                let cfv = self.traverse_avg(0, p, &spot.weights[1 - p], Dealt::default());
                v[p] = spot.weights[p]
                    .iter()
                    .zip(cfv.iter())
                    .map(|(&w, &val)| w as f64 * val as f64)
                    .sum::<f64>()
                    / denom;
            }
            ((br[0] - v[0]) + (br[1] - v[1])) / 2.0
        } else {
            (br[0] + br[1]) / 2.0
        }
    }

    /// Equity (win + tie/2 share against the opponent's reach distribution)
    /// for each of player p's hands, enumerating remaining board runouts.
    /// Returns NaN for hands with no compatible opponent holdings/runouts.
    pub fn equity(&self, p: usize, reach_o: &[f32], dealt: Dealt) -> Vec<f32> {
        equity_for_spot(&self.spot, p, reach_o, dealt)
    }
}

/// One hand of `p` against EACH hand of the opponent, over every way the
/// board can still run out: `[runouts the hand wins, runouts tied, runouts
/// the two hands can both be in]` per opponent hand. `equity_for_spot` for
/// a reach `r` is `Σ r·(wins + ties / 2) / Σ r·both` of this.
pub fn showdowns_against(
    spot: &crate::game::Spot,
    p: usize,
    i: usize,
    dealt: Dealt,
) -> Vec<[u32; 3]> {
    let o = 1 - p;
    let mut out = vec![[0u32; 3]; spot.hands[o].len()];
    let mask = spot.hands[p][i].mask;
    let mut board = |d: Dealt| {
        let eval = spot.river.get(&d);
        let Some(&(stren, _)) = eval.sorted[p].iter().find(|e| e.1 as usize == i) else {
            return;
        };
        for &(stren_o, j) in &eval.sorted[o] {
            let j = j as usize;
            if spot.hands[o][j].mask & mask != 0 {
                continue;
            }
            let row = &mut out[j];
            row[0] += u32::from(stren > stren_o);
            row[1] += u32::from(stren == stren_o);
            row[2] += 1;
        }
    };
    let free = |c: u8| spot.board_mask & (1 << c) == 0 && !dealt.contains(c);
    match spot.board.len() + dealt.len as usize {
        5 => board(dealt),
        4 => {
            for c in (0..52u8).filter(|&c| free(c)) {
                board(dealt.push(c));
            }
        }
        _ => {
            for t in (0..52u8).filter(|&c| free(c)) {
                for r in ((t + 1)..52).filter(|&c| free(c)) {
                    board(Dealt::default().push(t).push(r));
                }
            }
        }
    }
    out
}

/// Showdown equity depends on cards and opposing reach, not strategy arenas.
/// Shared by Solver and research storage callers; summation order is unchanged.
pub fn equity_for_spot(
    spot: &crate::game::Spot,
    p: usize,
    reach_o: &[f32],
    dealt: Dealt,
) -> Vec<f32> {
    let nh = spot.hands[p].len();
    let mut win = vec![0f64; nh];
    let mut tie = vec![0f64; nh];
    let mut valid = vec![0f64; nh];
    let board_len = spot.board.len() + dealt.len as usize;
    match board_len {
        5 => {
            sweep_buckets(
                spot.river.get(&dealt),
                p,
                &spot.hands[p],
                &spot.hands[1 - p],
                reach_o,
                &spot.same_combo[p],
                &mut win,
                &mut tie,
                &mut valid,
            );
        }
        4 => {
            for c in 0..52u8 {
                if spot.board_mask & (1 << c) != 0 || dealt.contains(c) {
                    continue;
                }
                let mut ro = reach_o.to_vec();
                let cm = 1u64 << c;
                for (j, h) in spot.hands[1 - p].iter().enumerate() {
                    if h.mask & cm != 0 {
                        ro[j] = 0.0;
                    }
                }
                sweep_buckets(
                    spot.river.get(&dealt.push(c)),
                    p,
                    &spot.hands[p],
                    &spot.hands[1 - p],
                    &ro,
                    &spot.same_combo[p],
                    &mut win,
                    &mut tie,
                    &mut valid,
                );
            }
        }
        _ => {
            for t in 0..52u8 {
                if spot.board_mask & (1 << t) != 0 {
                    continue;
                }
                let tm = 1u64 << t;
                let mut ro_t = reach_o.to_vec();
                for (j, h) in spot.hands[1 - p].iter().enumerate() {
                    if h.mask & tm != 0 {
                        ro_t[j] = 0.0;
                    }
                }
                for r in (t + 1)..52 {
                    if spot.board_mask & (1 << r) != 0 {
                        continue;
                    }
                    let rm = 1u64 << r;
                    let mut ro = ro_t.clone();
                    for (j, h) in spot.hands[1 - p].iter().enumerate() {
                        if h.mask & rm != 0 {
                            ro[j] = 0.0;
                        }
                    }
                    sweep_buckets(
                        spot.river.get(&Dealt::default().push(t).push(r)),
                        p,
                        &spot.hands[p],
                        &spot.hands[1 - p],
                        &ro,
                        &spot.same_combo[p],
                        &mut win,
                        &mut tie,
                        &mut valid,
                    );
                }
            }
        }
    }
    (0..nh)
        .map(|i| {
            if valid[i] > 1e-12 {
                ((win[i] + 0.5 * tie[i]) / valid[i]) as f32
            } else {
                f32::NAN
            }
        })
        .collect()
}
