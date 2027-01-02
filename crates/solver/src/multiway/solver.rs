//! Vectorized CFR for three-player postflop trees (CPU).
//!
//! Alternating updates: each iteration runs one traversal per player. A
//! traversal carries the traverser's reach and both opponents' reaches;
//! terminals use the exact three-player evaluators in `eval`. Chance nodes
//! parallelize over cards and fold suit-isomorphic cards onto one
//! representative, as the heads-up solver does.

use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, LazyLock, Mutex,
};

use rayon::{prelude::*, ThreadPool, ThreadPoolBuilder};
use serde::Serialize;

use super::{
    eval::{folded_cfv, terminal_cfv, Precision},
    game::MwSpot,
    tree::{MwNode, KIND_ACTION, KIND_CHANCE, KIND_TERM_FOLD, KIND_TERM_SHOWDOWN, NP},
};
use crate::{
    cfr::{regret_match, regret_match_inplace, regret_match_q, Algorithm, Discounts, RunOptions},
    exit::Exit,
    scratch::Buf,
    store::{Storage, Store},
    tree::SENTINEL,
    without_locks::{KeepsPlay, Kept},
};

/// The three players' reaches, once or several times over: a walk gives a row
/// of values for each (`EvalMode::Both` gives two rows for one).
pub(super) type Reaches<'a> = &'a [[&'a [f32]; NP]];
/// The player model put on each of the three, if any.
pub(super) type Models = [Option<Arc<crate::query::PlayerModel>>; NP];
/// The walk that goes on below a dealt card.
type Below<'a> = &'a (dyn Fn(Part, Reaches, Dealt, &mut [f32], &mut Spare) + Sync);

/// Maximum nested action-node parallel forks from a walk root. Bounds Rayon
/// work-stealing stack compounding on 1 MiB Windows threads while exposing
/// enough branches at the top of rivers and betting streets.
const MAX_ACTION_FORKS: u8 = 2;
const MAX_RIVER_ACTION_FORKS: u8 = 3;

/// A node and where all that is below it ends: the tree lists that right behind
/// the node, so this tells how much work it is.
#[derive(Clone, Copy)]
pub(super) struct Part {
    pub node: u32,
    end: u32,
    forks: u8,
}

impl Part {
    #[inline]
    pub(super) fn unforked(self) -> Self {
        Self { forks: 0, ..self }
    }

    #[inline]
    pub(super) fn next_fork(self) -> Self {
        Self {
            forks: self.forks.saturating_sub(1),
            ..self
        }
    }
}

/// How much work a branch has to be to go to another thread, some 50
/// microseconds: `MwSolver::work` counts its nodes times the hands of all
/// three, and a node by itself as `NODE` hands.
const APART: usize = 60_000;
const NODE: usize = 800;
/// The same where branches are only copied, which is five times as quick.
const COPIES: usize = 5 * APART;

/// The threads for a walk of less work than `FEW_FOR`: a river with a few
/// sizes. Its branches keep four busy. On all 32 of a big processor it took
/// longer, and ten times the processor time: the others look for work that is
/// not there. They are its own on a small processor too: among the threads of
/// a big solve that runs beside it, a river waits for that one's cards.
static FEW: LazyLock<Option<ThreadPool>> = LazyLock::new(|| {
    let all = rayon::current_num_threads();
    let few = ThreadPoolBuilder::new()
        .num_threads(all.min(4))
        .stack_size(8 * 1024 * 1024);
    (all > 1).then(|| few.build().ok()).flatten()
});
const FEW_FOR: usize = 40 * APART;

/// Hard caps on scratch buffers kept on `MwSolver` between walks: large enough
/// for a full three-way traversal's hot stack, small enough that wide multi-row
/// WHY calls cannot pin hundreds of megabytes forever.
const MAX_SHELF_SPARES: usize = 2;
const MAX_SPARE_ROOMS: usize = 32;
const MAX_SPARE_FLOATS: usize = 131_072; // 512 KiB per spare stack

/// Buffers for a walk to work in, handed down from node to node. Those of
/// `scratch` are asked for through thread-local storage, and with the GNU
/// toolchain on Windows each time counts up and down one number that all
/// threads share: a round took longer on 32 threads than on one.
pub(super) struct Spare<'a> {
    rooms: Vec<Vec<f32>>,
    shelf: &'a Shelf,
}

/// The buffers a thread had last and no walk has now. They are still in its
/// cache, and no other thread asks here: from one shelf for all, small trees
/// took longer than with new buffers each time.
#[derive(Default)]
#[repr(align(128))]
struct Shelf(Mutex<Vec<Vec<Vec<f32>>>>);
/// (from the 65th thread on two share one)
const SHELVES: usize = 64;

impl Drop for Spare<'_> {
    fn drop(&mut self) {
        let mut kept = 0usize;
        self.rooms.retain(|r| {
            if kept.saturating_add(r.capacity()) <= MAX_SPARE_FLOATS {
                kept += r.capacity();
                true
            } else {
                false
            }
        });
        if self.rooms.is_empty() {
            return;
        }
        let mut shelf = self.shelf.0.lock().unwrap_or_else(|e| e.into_inner());
        if shelf.len() < MAX_SHELF_SPARES {
            shelf.push(std::mem::take(&mut self.rooms));
        }
    }
}

impl Spare<'_> {
    /// `len` numbers or more, whatever they are: write before you read.
    pub(super) fn take(&mut self, len: usize) -> Vec<f32> {
        let room = self.rooms.pop().filter(|room| room.len() >= len);
        room.unwrap_or_else(|| vec![0.0; len])
    }

    pub(super) fn put_back(&mut self, room: Vec<f32>) {
        if self.rooms.len() < MAX_SPARE_ROOMS && room.capacity() <= MAX_SPARE_FLOATS {
            self.rooms.push(room);
        }
    }
}

/// The part of `reach` that takes an action played as often as `sigma` says.
#[inline]
pub(super) fn taking(reach: &[f32], sigma: &[f32], out: &mut [f32]) {
    for ((x, r), s) in out.iter_mut().zip(reach).zip(sigma) {
        *x = r * s;
    }
}

/// A card a chance node can deal: the card that stands for its suit twins,
/// and the suit swap (index into `suit_perms`) that leads to it.
#[derive(Clone, Copy)]
pub(super) struct NextCard {
    pub card: u8,
    pub stands: u8,
    pub swap: usize,
}

/// Cards dealt below the root board.
#[derive(Debug, Copy, Clone, Default)]
pub struct Dealt {
    pub cards: [u8; 2],
    pub len: u8,
}

impl Dealt {
    pub fn push(mut self, c: u8) -> Self {
        self.cards[self.len as usize] = c;
        self.len += 1;
        self
    }
    pub fn contains(&self, c: u8) -> bool {
        self.as_slice().contains(&c)
    }
    pub fn as_slice(&self) -> &[u8] {
        &self.cards[..self.len as usize]
    }
}

impl From<Dealt> for crate::game::Dealt {
    fn from(d: Dealt) -> Self {
        crate::game::Dealt {
            cards: d.cards,
            len: d.len,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct MwProgress {
    pub iteration: u32,
    /// Each player's best-response gain over its current EV, in chips.
    pub gaps: [f64; NP],
    /// Each player's EV under the average profile, in chips.
    pub evs: [f64; NP],
    /// Mean gap (NashConv / 3), in chips and in % of the starting pot.
    pub exploit_chips: f64,
    pub exploit_pct_pot: f64,
    pub elapsed_secs: f64,
}

impl MwProgress {
    pub(crate) fn new(
        iteration: u32,
        evs: [f64; NP],
        gaps: [f64; NP],
        pot: f64,
        elapsed_secs: f64,
    ) -> MwProgress {
        let mean = gaps.iter().sum::<f64>() / NP as f64;
        MwProgress {
            iteration,
            gaps,
            evs,
            exploit_chips: mean,
            exploit_pct_pot: mean / pot * 100.0,
            elapsed_secs,
        }
    }
}

/// What a player's hands play in a read-only traversal.
#[derive(Clone, Copy, PartialEq, Eq)]
enum EvalMode {
    BestResponse,
    Average,
    /// One row of values for each of the two, in this order. The others play
    /// the same against both, so a terminal is priced once.
    Both,
}

impl EvalMode {
    fn rows(self) -> usize {
        1 + (self == EvalMode::Both) as usize
    }
}

pub struct MwSolver {
    pub spot: Arc<MwSpot>,
    pub storage: Storage,
    pub regrets: [Store; NP],
    pub strat: [Store; NP],
    pub preds: Option<Box<[Store; NP]>>,
    pub iteration: u32,
    /// Iterations the regrets have behind them beyond `iteration`
    /// (`Discounts::regrets_ahead`).
    pub(crate) regrets_ahead: u32,
    pub algo: Algorithm,
    pub use_isomorphism: bool,
    /// Fixed strategies by node (na*nh, action-major).
    pub locks: std::collections::HashMap<u32, Vec<f32>>,
    /// Human-readable label per locked node (shown in the Browse lock list).
    pub lock_labels: std::collections::HashMap<u32, String>,
    /// The model put on each player, read through `MwSolver::model_of`.
    pub(super) models: Models,
    /// Undo/redo journal for UI/API lock edits (session-only, not saved).
    pub(crate) lock_history: crate::lock_history::LockHistory<Models>,
    /// A lock was set, changed or removed since the last solve step: what the
    /// averages hold answers another game (`restart_after_locks`).
    pub(crate) locks_moved: bool,
    /// The last solve step played locks.
    pub(super) solved_with_locks: bool,
    /// The play of the last solve without locks, while this one has some
    /// (`crate::without_locks`).
    pub(super) unlocked: Option<Box<Kept<super::without_locks::Play>>>,
    pub(super) sym_dirty: bool,
    shelves: Vec<Shelf>,
}

/// A new array of player `p`: regrets or predictions (`signed`), or sums.
fn new_store(spot: &MwSpot, storage: Storage, p: usize, signed: bool) -> Store {
    let len = spot.tree.data_size[p];
    match storage {
        Storage::F32 => Store::f32(len),
        Storage::Compressed if signed => Store::i16(len, spot.tree.nodes.len()),
        Storage::Compressed => Store::u16(len, spot.tree.nodes.len()),
    }
}

/// Where the numbers of player `p`'s decisions are: node, offset, length.
pub(super) fn blocks(
    spot: &MwSpot,
    p: usize,
) -> impl ParallelIterator<Item = (u32, u64, usize)> + '_ {
    let nodes = spot.tree.nodes.par_iter().enumerate();
    nodes
        .filter(move |(_, n)| n.kind == KIND_ACTION && n.player as usize == p)
        .map(move |(i, n)| {
            let len = n.num_children as usize * spot.hands[p].len();
            (i as u32, n.data_offset, len)
        })
}

impl MwSolver {
    pub fn new(spot: Arc<MwSpot>, storage: Storage) -> MwSolver {
        let new = |signed| std::array::from_fn(|p| new_store(&spot, storage, p, signed));
        MwSolver {
            regrets: new(true),
            strat: new(false),
            preds: None,
            spot,
            storage,
            iteration: 0,
            regrets_ahead: 0,
            algo: Algorithm::Dcfr,
            use_isomorphism: true,
            locks: Default::default(),
            lock_labels: Default::default(),
            models: Default::default(),
            lock_history: Default::default(),
            locks_moved: false,
            solved_with_locks: false,
            unlocked: None,
            sym_dirty: false,
            shelves: (0..SHELVES).map(|_| Shelf::default()).collect(),
        }
    }

    pub fn arena_bytes(&self) -> u64 {
        let mut t: u64 = self
            .regrets
            .iter()
            .chain(self.strat.iter())
            .map(Store::bytes)
            .sum();
        if let Some(p) = &self.preds {
            t += p.iter().map(Store::bytes).sum::<u64>();
        }
        t
    }

    fn ensure_preds(&mut self) {
        if self.preds.is_some() {
            return;
        }
        let new = |p| new_store(&self.spot, self.storage, p, true);
        self.preds = Some(Box::new(std::array::from_fn(new)));
    }

    #[inline]
    pub(super) fn node(&self, idx: u32) -> &MwNode {
        &self.spot.tree.nodes[idx as usize]
    }

    /// Player `p` has folded and nothing below `node` changes what that cost.
    pub(super) fn is_out(&self, node: &MwNode, p: usize) -> bool {
        node.live & (1 << p) == 0 && self.spot.icm.is_none()
    }

    pub fn iterate(&mut self) {
        self.iterate_until(&|| false);
    }

    /// One round that is left as soon as `quit` says so. Returns whether it
    /// was completed. The decisions it had finished keep what they learned
    /// and the others stay as they were, which a later round evens out, so it
    /// does not count as a round. A first round that is left goes back to the
    /// untouched spot: it has nothing worth showing yet.
    pub fn iterate_until(&mut self, quit: &(dyn Fn() -> bool + Sync)) -> bool {
        let exit = Exit::when(quit);
        if self.algo == Algorithm::PcfrPlus {
            self.ensure_preds();
        }
        self.sym_dirty = true;
        let moved = std::mem::take(&mut self.locks_moved);
        self.iteration += 1;
        let ahead = self.regrets_ahead;
        let disc = Discounts::multiway(self.algo, NP, self.spot.board.len(), self.iteration, ahead);
        let done = self.on_few(self.part_from(0), || {
            (0..NP).all(|p| {
                self.sweep(p, &disc, &exit);
                !exit.left()
            })
        });
        if done {
            self.solved_with_locks = self.has_locks();
        } else {
            self.iteration -= 1;
            self.locks_moved = moved;
            if self.iteration == 0 {
                self.reset_arenas();
            }
        }
        done
    }

    /// Buffers for a walk on this thread, back on their shelf once it is done.
    pub(super) fn spare(&self) -> Spare<'_> {
        let shelf = &self.shelves[rayon::current_thread_index().unwrap_or(0) % SHELVES];
        let rooms = shelf.0.lock().unwrap_or_else(|e| e.into_inner()).pop();
        Spare {
            rooms: rooms.unwrap_or_default(),
            shelf,
        }
    }

    /// Player p's part of a round.
    fn sweep(&self, p: usize, disc: &Discounts, exit: &Exit<'_>) {
        let reach = self.spot.weights.each_ref().map(|w| &w[..]);
        let mut out = vec![0f32; reach[p].len()];
        let (dealt, spare) = (Dealt::default(), &mut self.spare());
        self.cfr(
            self.part_from(0),
            p,
            reach,
            dealt,
            disc,
            exit,
            &mut out,
            spare,
        );
    }

    /// Does `walk`, which goes through `at`, with the `FEW` where that is little
    /// work. A thread that is in a pool already stays there.
    pub(super) fn on_few<T: Send>(&self, at: Part, walk: impl FnOnce() -> T + Send) -> T {
        let outside = rayon::current_thread_index().is_none();
        let little = outside && self.forks(at) && self.work(at) < FEW_FOR;
        match little.then(|| FEW.as_ref()).flatten() {
            Some(few) => few.install(walk),
            None => walk(),
        }
    }

    /// The part of a round in which player p learns, and nobody else.
    #[cfg(all(test, feature = "card"))]
    pub(super) fn learn(&mut self, p: usize) {
        self.sym_dirty = true;
        self.iteration += 1;
        let ahead = self.regrets_ahead;
        let disc = Discounts::multiway(self.algo, NP, self.spot.board.len(), self.iteration, ahead);
        self.sweep(p, &disc, &Exit::when(&|| false));
    }

    /// The children of `node`: by action, or by card with `SENTINEL` for none.
    #[inline]
    fn slots(&self, node: &MwNode) -> &[u32] {
        &self.spot.tree.children[node.children_start as usize..][..node.num_children as usize]
    }

    /// `node` with all that is below it.
    pub(super) fn part_from(&self, node: u32) -> Part {
        let mut last = node;
        let dealt = |slot: &&u32| **slot != SENTINEL;
        while let Some(&child) = self.slots(self.node(last)).iter().rfind(dealt) {
            last = child;
        }
        let forks = if self.node(node).street == 2 {
            MAX_RIVER_ACTION_FORKS
        } else {
            MAX_ACTION_FORKS
        };
        Part {
            node,
            end: last + 1,
            forks,
        }
    }

    /// The branch at one of the `slots` of the node `at`.
    #[inline]
    pub(super) fn below(&self, at: Part, slot: usize) -> Part {
        let slots = &self.slots(self.node(at.node))[slot..];
        let next = slots[1..].iter().find(|&&c| c != SENTINEL);
        Part {
            node: slots[0],
            end: *next.unwrap_or(&at.end),
            forks: at.forks,
        }
    }

    /// How much work `at` is, in the measure of `APART`.
    fn work(&self, at: Part) -> usize {
        let hands: usize = self.spot.hands.iter().map(Vec::len).sum();
        (at.end.max(at.node + 1) - at.node) as usize * (hands + NODE)
    }

    /// Whether the actions at `at` go to several threads: two of them or more
    /// have to be worth it.
    pub(super) fn forks(&self, at: Part) -> bool {
        let big = |at: Part| self.work(at) >= APART;
        let node = self.node(at.node);
        let actions = 0..node.num_children as usize;
        big(at)
            && node.kind == KIND_ACTION
            && actions.filter(|&a| big(self.below(at, a))).nth(1).is_some()
            && rayon::current_num_threads() > 1
    }

    /// Whether `each_action` at `at` will actually fan out onto parallel threads.
    #[inline]
    pub(super) fn will_fork(&self, at: Part) -> bool {
        at.forks > 0 && self.forks(at)
    }

    /// Has `value` work out a row of `vals` for each action at `at`, on several
    /// threads where that is worth it.
    pub(super) fn each_action(
        &self,
        at: Part,
        vals: &mut [f32],
        spare: &mut Spare,
        value: &(impl Fn(usize, Part, &mut [f32], &mut Spare) + Sync),
    ) {
        let len = vals.len() / self.node(at.node).num_children as usize;
        if self.will_fork(at) {
            let child_at = at.next_fork();
            let rows = vals.par_chunks_exact_mut(len).enumerate();
            rows.for_each_init(
                || self.spare(),
                |spare, (a, row)| value(a, self.below(child_at, a), row, spare),
            );
        } else {
            let rows = vals.chunks_exact_mut(len).enumerate();
            rows.for_each(|(a, row)| value(a, self.below(at, a), row, spare));
        }
    }

    pub fn current_strategy(&self, node_idx: u32, node: &MwNode, sigma: &mut [f32]) {
        if let Some(lock) = self.locks.get(&node_idx) {
            sigma.copy_from_slice(lock);
            return;
        }
        let p = node.player as usize;
        let nh = self.spot.hands[p].len();
        let na = node.num_children as usize;
        let n = na * nh;
        let off = node.data_offset;
        let preds = if self.algo == Algorithm::PcfrPlus {
            self.preds.as_deref()
        } else {
            None
        };
        match (&self.regrets[p], preds) {
            (Store::F32(rb), None) => regret_match(unsafe { rb.slice(off, n) }, na, nh, sigma),
            (Store::F32(rb), Some(pr)) => {
                let r = unsafe { rb.slice(off, n) };
                let Store::F32(pb) = &pr[p] else {
                    unreachable!()
                };
                let pv = unsafe { pb.slice(off, n) };
                for i in 0..n {
                    sigma[i] = r[i].max(0.0) + pv[i];
                }
                regret_match_inplace(sigma, na, nh);
            }
            (Store::I16 { q, .. }, None) => {
                regret_match_q(unsafe { q.slice(off, n) }, na, nh, sigma)
            }
            (Store::I16 { q, scale }, Some(pr)) => {
                let qr = unsafe { q.slice(off, n) };
                let kr = unsafe { scale.read_at(node_idx as usize) } / 32767.0;
                let Store::I16 { q: pq, scale: ps } = &pr[p] else {
                    unreachable!()
                };
                let qp = unsafe { pq.slice(off, n) };
                let kp = unsafe { ps.read_at(node_idx as usize) } / 32767.0;
                for i in 0..n {
                    sigma[i] = qr[i].max(0) as f32 * kr + qp[i] as f32 * kp;
                }
                regret_match_inplace(sigma, na, nh);
            }
            _ => unreachable!("regret store mismatch"),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn update_node(
        &self,
        node_idx: u32,
        node: &MwNode,
        p: usize,
        sigma: &[f32],
        vals: &[f32],
        out: &[f32],
        reach_p: &[f32],
        disc: &Discounts,
        spare: &mut Spare,
    ) {
        let nh = self.spot.hands[p].len();
        let na = node.num_children as usize;
        let n = na * nh;
        let off = node.data_offset;
        let preds = if self.algo == Algorithm::PcfrPlus {
            self.preds.as_deref()
        } else {
            None
        };
        match self.storage {
            Storage::F32 => {
                let Store::F32(rb) = &self.regrets[p] else {
                    unreachable!()
                };
                let Store::F32(sb) = &self.strat[p] else {
                    unreachable!()
                };
                let regrets = unsafe { rb.slice(off, n) };
                let strat = unsafe { sb.slice(off, n) };
                for a in 0..na {
                    let base = a * nh;
                    for i in 0..nh {
                        let r = regrets[base + i];
                        let d = if r > 0.0 { disc.pos } else { disc.neg };
                        regrets[base + i] = r * d + (vals[base + i] - out[i]);
                        strat[base + i] =
                            strat[base + i] * disc.strat + reach_p[i] * sigma[base + i];
                    }
                }
                if let Some(pr) = preds {
                    let Store::F32(pb) = &pr[p] else {
                        unreachable!()
                    };
                    let pv = unsafe { pb.slice(off, n) };
                    for a in 0..na {
                        for i in 0..nh {
                            pv[a * nh + i] = vals[a * nh + i] - out[i];
                        }
                    }
                }
            }
            Storage::Compressed => {
                let Store::I16 {
                    q: rq,
                    scale: rscale,
                } = &self.regrets[p]
                else {
                    unreachable!()
                };
                let Store::U16 {
                    q: sq,
                    scale: sscale,
                } = &self.strat[p]
                else {
                    unreachable!()
                };
                let rq = unsafe { rq.slice(off, n) };
                let sq = unsafe { sq.slice(off, n) };
                let kr = unsafe { rscale.read_at(node_idx as usize) } / 32767.0;
                let kss = unsafe { sscale.read_at(node_idx as usize) } / 65535.0 * disc.strat;
                let mut room = spare.take(2 * n);
                let (rbuf, sbuf) = room[..2 * n].split_at_mut(n);
                let (mut rmax, mut smax) = (0f32, 0f32);
                for a in 0..na {
                    let base = a * nh;
                    for i in 0..nh {
                        let qv = rq[base + i];
                        let d = if qv > 0 { disc.pos } else { disc.neg };
                        let nr = qv as f32 * kr * d + (vals[base + i] - out[i]);
                        rbuf[base + i] = nr;
                        rmax = rmax.max(nr.abs());
                        let s = sq[base + i] as f32 * kss + reach_p[i] * sigma[base + i];
                        sbuf[base + i] = s;
                        smax = smax.max(s);
                    }
                }
                unsafe {
                    let seed = ((self.iteration as u64) << 32) | node_idx as u64;
                    rscale.write_at(
                        node_idx as usize,
                        crate::store::quantize_i16_unbiased(rbuf, rmax, rq, seed),
                    );
                    sscale.write_at(
                        node_idx as usize,
                        crate::store::quantize_u16_unbiased(
                            sbuf,
                            smax,
                            sq,
                            seed ^ 0xD1B5_4A32_D192_ED03,
                        ),
                    );
                }
                if let Some(pr) = preds {
                    let mut pmax = 0f32;
                    for a in 0..na {
                        for i in 0..nh {
                            let d = vals[a * nh + i] - out[i];
                            rbuf[a * nh + i] = d;
                            pmax = pmax.max(d.abs());
                        }
                    }
                    let Store::I16 { q: pq, scale: ps } = &pr[p] else {
                        unreachable!()
                    };
                    unsafe {
                        ps.write_at(
                            node_idx as usize,
                            crate::store::quantize_i16(rbuf, pmax, pq.slice(off, n)),
                        );
                    }
                }
                spare.put_back(room);
            }
        }
    }

    /// Vector CFR traversal for traverser `p`. Both opponents have hands left
    /// (`fade` is for where one has none), and `out` must be zeroed. Once
    /// `exit` was taken `out` is not whole: nothing is learned from it and the
    /// caller throws it away.
    #[allow(clippy::too_many_arguments)]
    fn cfr(
        &self,
        at: Part,
        p: usize,
        reach: [&[f32]; NP],
        dealt: Dealt,
        disc: &Discounts,
        exit: &Exit<'_>,
        out: &mut [f32],
        spare: &mut Spare,
    ) {
        if exit.left() {
            return;
        }
        let node = self.node(at.node);
        let spot = &*self.spot;
        // Mirror images of a hand get its very numbers. Added up in another
        // order theirs could end in another digit, and where two actions win
        // as much, regret matching makes a whole decision out of that.
        let mirror = |out: &mut [f32]| {
            let mirrors = spot.mirrors(p, dealt.as_slice());
            let mirrors = mirrors.filter(|_| self.use_isomorphism);
            for (h, &first) in mirrors.into_iter().flatten().enumerate() {
                out[h] = out[first as usize];
            }
        };
        if self.is_out(node, p) {
            folded_cfv::<f32>(spot, node, p, reach, out);
            return mirror(out);
        }
        match node.kind {
            KIND_TERM_FOLD | KIND_TERM_SHOWDOWN => {
                terminal_cfv::<f32>(spot, node, dealt.as_slice(), p, reach, out, None);
                mirror(out);
            }
            KIND_CHANCE => {
                let below = |c: Part, r: Reaches, d, out: &mut [f32], spare: &mut Spare| {
                    if opponents_dead(p, &r[0]) {
                        self.fade(c, p, r[0][p], d, disc, exit, spare);
                    } else {
                        self.cfr(c, p, r[0], d, disc, exit, out, spare);
                    }
                };
                self.chance_node(at, p, &[reach], dealt, exit, out, spare, &below);
                mirror(out);
            }
            KIND_ACTION => {
                let na = node.num_children as usize;
                let actor = node.player as usize;
                let (nh, nh_a) = (out.len(), spot.hands[actor].len());
                let mut room = spare.take(na * (nh_a + nh) + nh);
                let (sigma, rest) = room.split_at_mut(na * nh_a);
                let (vals, rest) = rest.split_at_mut(na * nh);
                self.current_strategy(at.node, node, sigma);
                let sig = |a: usize| &sigma[a * nh_a..(a + 1) * nh_a];
                // A fold costs the chips put in times what the others can hold. A
                // showdown right after this decision finds that weight on its way,
                // so p's two are worked out together.
                let child = |a: usize| self.node(spot.tree.child(node, a));
                let showdown = |a: &usize| child(*a).kind == KIND_TERM_SHOWDOWN;
                let shown = (0..na).rfind(showdown).filter(|_| actor == p);
                let fold = shown.and_then(|_| (0..na).find(|&a| self.is_out(child(a), p)));
                if let Some(a) = shown {
                    let (shows, mass) = (&mut vals[a * nh..][..nh], &mut rest[..nh]);
                    shows.fill(0.0);
                    mass.fill(0.0);
                    let dealt = dealt.as_slice();
                    terminal_cfv::<f32>(spot, child(a), dealt, p, reach, shows, Some(mass));
                    mirror(shows);
                    mirror(mass);
                    if let Some(a) = fold {
                        let lost = -child(a).put[p];
                        let folds = vals[a * nh..][..nh].iter_mut();
                        folds.zip(&*mass).for_each(|(v, m)| *v = lost * m);
                    }
                }
                let value = |a: usize, below: Part, vals: &mut [f32], spare: &mut Spare| {
                    if shown == Some(a) || fold == Some(a) {
                        return;
                    }
                    let mut room = spare.take(nh_a);
                    let taken = &mut room[..nh_a];
                    taking(reach[actor], sig(a), taken);
                    vals.fill(0.0);
                    if actor != p && gone(taken) {
                        self.fade(below, p, reach[p], dealt, disc, exit, spare);
                    } else {
                        let mut r = reach;
                        r[actor] = taken;
                        self.cfr(below, p, r, dealt, disc, exit, vals, spare);
                    }
                    spare.put_back(room);
                };
                self.each_action(at, vals, spare, &value);
                if exit.left() {
                    return;
                }
                let rows = sigma.chunks_exact(nh_a).zip(vals.chunks_exact(nh));
                if actor != p {
                    rows.for_each(|(_, vals)| add(out, vals));
                } else {
                    for (sig, vals) in rows {
                        let hands = out.iter_mut().zip(sig).zip(vals);
                        hands.for_each(|((o, s), v)| *o += s * v);
                    }
                    if !self.locks.contains_key(&at.node) {
                        let own = reach[p];
                        self.update_node(at.node, node, p, sigma, vals, out, own, disc, spare);
                    }
                }
                spare.put_back(room);
            }
            _ => unreachable!(),
        }
    }

    /// `cfr` where an opponent has no hand left: nothing is won or lost any
    /// more, and p's decisions only go through what a round does to them all.
    #[allow(clippy::too_many_arguments)]
    fn fade(
        &self,
        at: Part,
        p: usize,
        own: &[f32],
        dealt: Dealt,
        disc: &Discounts,
        exit: &Exit<'_>,
        spare: &mut Spare,
    ) {
        let node = self.node(at.node);
        if node.live & (1 << p) == 0 || exit.left() {
            return; // (who has folded decides nothing)
        }
        let (na, nh) = (node.num_children as usize, own.len());
        match node.kind {
            KIND_CHANCE => {
                let reps: Vec<u8> = self
                    .next_cards(node, dealt)
                    .into_iter()
                    .filter(|n| n.card == n.stands)
                    .map(|n| n.card)
                    .collect();
                let card = reps
                    .first()
                    .map_or(1, |&c| self.work(self.below(at, c as usize)));
                let min_len = (APART / card).max(1);
                let par = reps.len() > min_len && rayon::current_num_threads() > 1;
                let child_at = if par { at.unforked() } else { at };
                let walk = |spare: &mut Spare, c: u8| {
                    if exit.now() {
                        return;
                    }
                    let mut room = spare.take(nh);
                    self.without(p, c, own, &mut room[..nh]);
                    let (below, dealt) = (self.below(child_at, c as usize), dealt.push(c));
                    self.fade(below, p, &room[..nh], dealt, disc, exit, spare);
                    spare.put_back(room);
                };
                if par {
                    reps.par_iter()
                        .with_min_len(min_len)
                        .for_each_init(|| self.spare(), |spare, &c| walk(spare, c));
                } else {
                    for c in reps {
                        walk(spare, c);
                    }
                }
            }
            KIND_ACTION if node.player as usize != p => {
                for a in 0..na {
                    self.fade(self.below(at, a), p, own, dealt, disc, exit, spare);
                }
            }
            KIND_ACTION => {
                let mut room = spare.take((2 * na + 1) * nh);
                let (sigma, zeros) = room.split_at_mut(na * nh);
                self.current_strategy(at.node, node, sigma);
                for (a, sig) in sigma.chunks_exact(nh).enumerate() {
                    let taken = &mut zeros[..nh];
                    taking(own, sig, taken);
                    self.fade(self.below(at, a), p, taken, dealt, disc, exit, spare);
                }
                if exit.left() {
                    return;
                }
                if !self.locks.contains_key(&at.node) {
                    let zeros = &mut zeros[..(na + 1) * nh];
                    zeros.fill(0.0);
                    let (vals, out) = zeros.split_at(na * nh);
                    self.update_node(at.node, node, p, sigma, vals, out, own, disc, spare);
                }
                spare.put_back(room);
            }
            _ => {}
        }
    }

    /// The cards `node` can deal.
    pub(super) fn next_cards(&self, node: &MwNode, dealt: Dealt) -> Vec<NextCard> {
        let spot = &*self.spot;
        let valid = if self.use_isomorphism && spot.suit_perms.len() > 1 {
            spot.perms_fixing(dealt.as_slice())
        } else {
            Vec::new()
        };
        (0..52u8)
            .filter(|&c| {
                spot.tree.children[node.children_start as usize + c as usize] != SENTINEL
                    && !dealt.contains(c)
            })
            .map(|card| {
                let (stands, swap) = spot.card_rep(card, &valid);
                NextCard { card, stands, swap }
            })
            .collect()
    }

    /// What of player o's `reach` is left once card `c` has come.
    fn without(&self, o: usize, c: u8, reach: &[f32], out: &mut [f32]) {
        let cm = 1u64 << c;
        for ((x, h), &r) in out.iter_mut().zip(&self.spot.hands[o]).zip(reach) {
            *x = if h.mask & cm != 0 { 0.0 } else { r };
        }
    }

    /// The values below one card of the chance node `at`, with the hands that
    /// hold it out of the reaches. `out` may be anything before.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn card_values(
        &self,
        at: Part,
        reach: Reaches,
        dealt: Dealt,
        c: u8,
        out: &mut [f32],
        spare: &mut Spare,
        below: Below,
    ) {
        let hands: usize = self.spot.hands.iter().map(Vec::len).sum();
        let mut room = spare.take(reach.len() * hands);
        let mut rest = &mut room[..];
        let mut left = |o: usize, r: &[f32]| {
            let to = rest.split_off_mut(..r.len()).unwrap();
            self.without(o, c, r, to);
            &*to
        };
        let rows = reach.iter().map(|r| std::array::from_fn(|o| left(o, r[o])));
        let rows: Vec<[&[f32]; NP]> = rows.collect();
        out.fill(0.0);
        below(self.below(at, c as usize), &rows, dealt.push(c), out, spare);
        spare.put_back(room);
    }

    /// Adds to `out` what a card brings, read off `co`, the values of the
    /// card that stands for it.
    pub(super) fn add_card(&self, p: usize, next: &NextCard, co: &[f32], out: &mut [f32]) {
        let spot = &*self.spot;
        let cm = 1u64 << next.card;
        if next.card == next.stands {
            for (i, h) in spot.hands[p].iter().enumerate() {
                if h.mask & cm == 0 {
                    out[i] += co[i];
                }
            }
        } else {
            let tbl = &spot.hand_perm[p][next.swap];
            for (i, h) in spot.hands[p].iter().enumerate() {
                if h.mask & cm == 0 {
                    out[i] += co[tbl[i] as usize];
                }
            }
        }
    }

    /// Chance node shared by all traversals: zero hands holding the dealt
    /// card, recurse once per suit orbit, synthesize the rest by permuting
    /// hand indices, then divide by the number of possible cards. `out` may
    /// hold several rows of values, and stays as it is once `exit` was taken.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn chance_node(
        &self,
        at: Part,
        p: usize,
        reach: Reaches,
        dealt: Dealt,
        exit: &Exit<'_>,
        out: &mut [f32],
        spare: &mut Spare,
        below: Below,
    ) {
        let node = self.node(at.node);
        let cards = self.next_cards(node, dealt);
        let reps: Vec<u8> = cards
            .iter()
            .filter(|n| n.card == n.stands)
            .map(|n| n.card)
            .collect();
        let len = out.len();
        let mut room = spare.take(reps.len() * len);
        let values = &mut room[..reps.len() * len];
        // (several small cards to a thread at a time)
        let card = reps
            .first()
            .map_or(1, |&c| self.work(self.below(at, c as usize)));
        let min_len = (APART / card).max(1);
        if reps.len() > min_len && rayon::current_num_threads() > 1 {
            let child_at = at.unforked();
            let rows = values
                .par_chunks_exact_mut(len)
                .zip(&reps)
                .with_min_len(min_len);
            let value = |spare: &mut Spare, (values, &c): (&mut [f32], &u8)| {
                if !exit.now() {
                    self.card_values(child_at, reach, dealt, c, values, spare, below);
                }
            };
            rows.for_each_init(|| self.spare(), value);
        } else {
            for (values, &c) in values.chunks_exact_mut(len).zip(&reps) {
                if !exit.now() {
                    self.card_values(at, reach, dealt, c, values, spare, below);
                }
            }
        }
        if exit.left() {
            return;
        }
        let nh = self.spot.hands[p].len();
        for next in &cards {
            let of = reps.iter().position(|&c| c == next.stands);
            let co = &values[of.expect("orbit representative traversed") * len..][..len];
            for (co, out) in co.chunks_exact(nh).zip(out.chunks_exact_mut(nh)) {
                self.add_card(p, next, co, out);
            }
        }
        let inv = 1.0 / possible_cards(node);
        for x in out.iter_mut() {
            *x *= inv;
        }
        spare.put_back(room);
    }

    /// Normalized cumulative strategy from the strategy arena, IGNORING any
    /// lock on the node. Internal helper taking a verified node index from
    /// this solver's tree so external offsets cannot reach unsafe reads.
    pub(super) fn solved_strategy_into(&self, node_idx: u32, sigma: &mut [f32]) {
        let node = self.node(node_idx);
        assert_eq!(
            node.kind, KIND_ACTION,
            "solved_strategy_into on non-action node"
        );
        let p = node.player as usize;
        let nh = self.spot.hands[p].len();
        let na = node.num_children as usize;
        assert_eq!(sigma.len(), na * nh, "sigma length mismatch");
        unsafe { self.strat[p].read_f32(node_idx, node.data_offset, na * nh, sigma) };
        // Action by action over a block of hands, as `regret_match` goes: that
        // compiles to vector code.
        const BLOCK: usize = 64;
        let even = 1.0 / na as f32;
        for from in (0..nh).step_by(BLOCK) {
            let len = BLOCK.min(nh - from);
            let mut sum = [0f32; BLOCK];
            for row in sigma.chunks_exact(nh) {
                let row = sum.iter_mut().zip(&row[from..][..len]);
                row.for_each(|(s, x)| *s += x.max(0.0));
            }
            for row in sigma.chunks_exact_mut(nh) {
                for (x, &s) in row[from..][..len].iter_mut().zip(&sum) {
                    *x = if s > 0.0 { x.max(0.0) / s } else { even };
                }
            }
        }
    }

    /// Normalized cumulative strategy (or the lock) for an action node.
    pub fn average_strategy_into(&self, node_idx: u32, _node: &MwNode, sigma: &mut [f32]) {
        if let Some(lock) = self.locks.get(&node_idx) {
            sigma.copy_from_slice(lock);
            return;
        }
        self.solved_strategy_into(node_idx, sigma);
    }

    pub fn average_strategy(&self, node_idx: u32) -> Vec<f32> {
        let node = self.node(node_idx);
        let n = node.num_children as usize * self.spot.hands[node.player as usize].len();
        let mut v = vec![0f32; n];
        self.average_strategy_into(node_idx, node, &mut v);
        v
    }

    /// Read-only traversal: player `p` plays as `mode` says, the others play
    /// their average strategies. `out` holds a row of values per
    /// `EvalMode::rows` and must be zeroed; once `exit` was taken they are not
    /// whole.
    #[allow(clippy::too_many_arguments)]
    fn eval_into<R: Precision>(
        &self,
        at: Part,
        p: usize,
        reach: [&[f32]; NP],
        dealt: Dealt,
        mode: EvalMode,
        exit: &Exit<'_>,
        out: &mut [f32],
        spare: &mut Spare,
    ) {
        if opponents_dead(p, &reach) || exit.left() {
            return;
        }
        let node = self.node(at.node);
        let spot = &*self.spot;
        let nh = spot.hands[p].len();
        let over = self.is_out(node, p);
        if over || matches!(node.kind, KIND_TERM_FOLD | KIND_TERM_SHOWDOWN) {
            let (first, rest) = out.split_at_mut(nh);
            if over {
                folded_cfv::<R>(spot, node, p, reach, first);
            } else {
                terminal_cfv::<R>(spot, node, dealt.as_slice(), p, reach, first, None);
            }
            rest.chunks_exact_mut(nh)
                .for_each(|row| row.copy_from_slice(first));
            return;
        }
        match node.kind {
            KIND_CHANCE => {
                let below = |c: Part, r: Reaches, d, out: &mut [f32], spare: &mut Spare| {
                    self.eval_into::<R>(c, p, r[0], d, mode, exit, out, spare)
                };
                self.chance_node(at, p, &[reach], dealt, exit, out, spare, &below)
            }
            KIND_ACTION => {
                let na = node.num_children as usize;
                let actor = node.player as usize;
                let (len, nh_a) = (out.len(), spot.hands[actor].len());
                let mut room = spare.take(na * (nh_a + len));
                let (sigma, rest) = room.split_at_mut(na * nh_a);
                let vals = &mut rest[..na * len];
                self.average_strategy_into(at.node, node, sigma);
                let sig = |a: usize| &sigma[a * nh_a..(a + 1) * nh_a];
                let value = |a: usize, below: Part, vals: &mut [f32], spare: &mut Spare| {
                    vals.fill(0.0);
                    if actor != p {
                        let mut room = spare.take(nh_a);
                        let taken = &mut room[..nh_a];
                        taking(reach[actor], sig(a), taken);
                        let mut r = reach;
                        r[actor] = taken;
                        self.eval_into::<R>(below, p, r, dealt, mode, exit, vals, spare);
                        spare.put_back(room);
                    } else {
                        self.eval_into::<R>(below, p, reach, dealt, mode, exit, vals, spare);
                    }
                };
                let free = mode != EvalMode::Average && !self.locks.contains_key(&at.node);
                self.each_action(at, vals, spare, &value);
                if exit.left() {
                    return;
                }
                for (a, vals) in vals.chunks_exact(len).enumerate() {
                    if actor != p {
                        add(out, vals);
                        continue;
                    }
                    let rows = out.chunks_exact_mut(nh).zip(vals.chunks_exact(nh));
                    for (k, (out, vals)) in rows.enumerate() {
                        let hands = out.iter_mut().zip(vals);
                        if !free || k > 0 {
                            hands.zip(sig(a)).for_each(|((o, v), s)| *o += s * v);
                        } else if a == 0 {
                            hands.for_each(|(o, v)| *o = *v);
                        } else {
                            hands.for_each(|(o, v)| *o = o.max(*v));
                        }
                    }
                }
                spare.put_back(room);
            }
            _ => unreachable!(),
        }
    }

    /// Per-hand counterfactual values for `p` from `node_idx` given reaches.
    pub fn node_values(
        &self,
        node_idx: u32,
        p: usize,
        reach: [&[f32]; NP],
        dealt: Dealt,
        best_response: bool,
    ) -> Vec<f32> {
        let mut out = vec![0f32; self.spot.hands[p].len()];
        let mode = if best_response {
            EvalMode::BestResponse
        } else {
            EvalMode::Average
        };
        let (at, exit) = (self.part_from(node_idx), Exit::when(&|| false));
        self.on_few(at, || {
            let spare = &mut self.spare();
            self.eval_into::<f64>(at, p, reach, dealt, mode, &exit, &mut out, spare);
        });
        out
    }

    /// `node_values` of `p`'s best response and of its average strategy, in one
    /// walk.
    pub(super) fn best_and_solved_values(
        &self,
        node_idx: u32,
        p: usize,
        reach: [&[f32]; NP],
        dealt: Dealt,
    ) -> [Vec<f32>; 2] {
        let nh = self.spot.hands[p].len();
        let mut best = vec![0f32; EvalMode::Both.rows() * nh];
        let (at, exit) = (self.part_from(node_idx), Exit::when(&|| false));
        self.on_few(at, || {
            let spare = &mut self.spare();
            self.eval_into::<f64>(at, p, reach, dealt, EvalMode::Both, &exit, &mut best, spare);
        });
        let solved = best.split_off(nh);
        [best, solved]
    }

    /// Root EVs and best-response gaps for all three players, in chips.
    pub fn exploitability(&self) -> ([f64; NP], [f64; NP]) {
        self.exploitability_until(&|| false).unwrap()
    }

    fn exploitability_until(
        &self,
        quit: &(dyn Fn() -> bool + Sync),
    ) -> Option<([f64; NP], [f64; NP])> {
        let exit = Exit::when(quit);
        let w = &self.spot.weights;
        let reach = [&w[0][..], &w[1][..], &w[2][..]];
        let denom = self.spot.root_triple_mass();
        let walk = |p: usize, at: Part| {
            let dot = |v: &[f32]| {
                w[p].iter()
                    .zip(v)
                    .map(|(&a, &b)| a as f64 * b as f64)
                    .sum::<f64>()
                    / denom
            };
            let nh = w[p].len();
            let mut vals = vec![0f32; EvalMode::Both.rows() * nh];
            let (dealt, mode) = (Dealt::default(), EvalMode::Both);
            let spare = &mut self.spare();
            self.eval_into::<f32>(at, p, reach, dealt, mode, &exit, &mut vals, spare);
            [dot(&vals[..nh]), dot(&vals[nh..])]
        };
        // all three at once where that is worth it
        let at = self.part_from(0);
        let mut of = [[0f64; 2]; NP];
        self.on_few(at, || {
            if self.work(at) >= APART && rayon::current_num_threads() > 1 {
                let child_at = at.next_fork();
                of.par_iter_mut()
                    .with_min_len(1)
                    .enumerate()
                    .for_each(|(p, of)| *of = walk(p, child_at));
            } else {
                for (p, of) in of.iter_mut().enumerate() {
                    *of = walk(p, at);
                }
            }
        });
        if exit.left() {
            return None;
        }
        let evs = of.map(|[_, ev]| ev);
        Some((evs, of.map(|[best, ev]| (best - ev).max(0.0))))
    }

    pub fn progress(&self, elapsed: f64) -> MwProgress {
        self.progress_until(elapsed, &|| false).unwrap()
    }

    /// `progress`, or None when `quit` said so before it was done.
    pub fn progress_until(
        &self,
        elapsed: f64,
        quit: &(dyn Fn() -> bool + Sync),
    ) -> Option<MwProgress> {
        let (evs, gaps) = self.exploitability_until(quit)?;
        let pot = self.spot.tree.config.starting_pot;
        Some(MwProgress::new(self.iteration, evs, gaps, pot, elapsed))
    }

    pub fn run(
        &mut self,
        opts: &RunOptions,
        stop: &AtomicBool,
        mut on_progress: impl FnMut(&MwProgress),
    ) -> Option<MwProgress> {
        let start = std::time::Instant::now();
        let mut last = None;
        while self.iteration < opts.max_iterations && !stop.load(Ordering::Relaxed) {
            self.iterate();
            if self.iteration.is_multiple_of(opts.check_every.max(1))
                || self.iteration >= opts.max_iterations
            {
                let pr = self.progress(start.elapsed().as_secs_f64());
                on_progress(&pr);
                let done = pr.exploit_pct_pot <= opts.target_exploit_pct;
                last = Some(pr);
                if done {
                    break;
                }
            }
        }
        last
    }

    /// Copy representative branches onto their suit-isomorphic siblings so
    /// every node holds its own data (needed before queries and saves).
    pub fn ensure_symmetric(&mut self) {
        if !self.sym_dirty || !self.use_isomorphism || self.spot.suit_perms.len() <= 1 {
            self.sym_dirty = false;
            return;
        }
        let at = self.part_from(0);
        self.on_few(at, || self.symmetrize(at, Dealt::default()));
        self.sym_dirty = false;
    }

    pub fn mark_sym_dirty(&mut self) {
        self.sym_dirty = true;
    }

    /// Multiply the sums behind every average strategy by `k` (> 0): the
    /// averages stay as they are, later rounds outweigh them sooner.
    pub fn scale_averages(&mut self, k: f32) {
        for store in &mut self.strat {
            store.scale_by(k);
        }
    }

    /// Whether a lock was set, changed or removed since the last solve step.
    pub fn locks_moved(&self) -> bool {
        self.locks_moved
    }

    /// The change of the locks needs no restart: the solve goes on as it is.
    pub fn accept_locks(&mut self) {
        self.set_locks_moved(false);
    }

    /// What the averages hold answers the locks there are now, unless `moved`.
    pub(super) fn set_locks_moved(&mut self, moved: bool) {
        self.locks_moved = moved;
        if !moved {
            self.solved_with_locks = self.has_locks();
        }
    }

    /// Mark locks as pending a restart.
    pub fn mark_locks_moved(&mut self) {
        self.locks_moved = true;
    }

    /// Go on after locks changed: the regrets stay, the averages are scaled so
    /// that the old answer counts as `WARM_CLOCK` rounds, and the discount clock
    /// goes back to there (as heads-up `Solver::restart_after_locks`).
    /// Leaves `locks_moved` set until the first adapted iteration completes
    /// (`iterate()`), so an interrupted restart never prematurely clears the
    /// stale-solve state. Returns true if the solve restarted.
    pub fn restart_after_locks(&mut self, rounds: u32) -> bool {
        if rounds > crate::warm::WARM_CLOCK && self.algo == Algorithm::Dcfr {
            self.scale_averages(crate::warm::WARM_CLOCK as f32 / rounds as f32);
            self.iteration = crate::warm::WARM_CLOCK;
            self.regrets_ahead = crate::warm::warm_ahead_of_three(self.spot.board.len());
            self.mark_sym_dirty();
            true
        } else {
            false
        }
    }

    /// Replace solve arenas and counters from a freshly downloaded GPU solver
    /// of the SAME spot. Preserves session `lock_labels` and `lock_history`
    /// when both hold the same active lock set; if the GPU solved a different
    /// lock set, adopts the GPU's locks and clears stale edit history so
    /// arenas and lock rules stay coherent.
    pub fn adopt_from_gpu(&mut self, fresh: MwSolver) -> Result<(), String> {
        if !Arc::ptr_eq(&self.spot, &fresh.spot) {
            return Err("cannot adopt GPU solve from a different spot".into());
        }
        self.storage = fresh.storage;
        self.regrets = fresh.regrets;
        self.strat = fresh.strat;
        self.preds = fresh.preds;
        self.iteration = fresh.iteration;
        self.regrets_ahead = fresh.regrets_ahead;
        self.algo = fresh.algo;
        self.adopt_locks(
            &fresh.locks,
            &fresh.lock_labels,
            &fresh.models,
            fresh.use_isomorphism,
        );
        self.set_locks_moved(fresh.locks_moved);
        if fresh.sym_dirty || !self.locks.is_empty() {
            self.sym_dirty = true;
        }
        Ok(())
    }

    /// Take over the locks and the symmetry mode the card solved with. Labels,
    /// player models and edit history stay where they still fit.
    pub(super) fn adopt_locks(
        &mut self,
        locks: &std::collections::HashMap<u32, Vec<f32>>,
        labels: &std::collections::HashMap<u32, String>,
        models: &Models,
        use_isomorphism: bool,
    ) {
        if self.locks != *locks {
            self.locks = locks.clone();
            self.lock_labels = labels.clone();
            self.models = models.clone();
            self.lock_history.clear();
        } else if self.use_isomorphism != use_isomorphism {
            // Undo/redo entries store canonical node indices for the previous
            // symmetry mode and cannot safely replay under a different mode.
            self.lock_history.clear();
        }
        self.use_isomorphism = use_isomorphism;
    }

    /// Goes on from here with its numbers kept in `storage`, with all it has
    /// learned (16 bits round it). One array after the other: only one is there
    /// twice at a time.
    pub fn keep_in(&mut self, storage: Storage) {
        if storage == self.storage {
            return;
        }
        let spot = self.spot.clone();
        let change = |stores: &mut [Store; NP], signed: bool| {
            for (p, store) in stores.iter_mut().enumerate() {
                let new = new_store(&spot, storage, p, signed);
                new.take_over(store, blocks(&spot, p));
                *store = new;
            }
        };
        change(&mut self.regrets, true);
        change(&mut self.strat, false);
        if let Some(preds) = &mut self.preds {
            change(preds, true);
        }
        self.storage = storage;
    }

    /// Clear learned arenas back to iteration 0 while preserving session locks
    /// and history (used when an interrupted warm start produces zero rounds).
    pub fn reset_arenas(&mut self) {
        for s in self.regrets.iter_mut().chain(self.strat.iter_mut()) {
            s.clear();
        }
        if let Some(p) = &mut self.preds {
            for s in p.iter_mut() {
                s.clear();
            }
        }
        self.iteration = 0;
        self.regrets_ahead = 0;
        self.sym_dirty = !self.locks.is_empty();
    }

    fn symmetrize(&self, at: Part, dealt: Dealt) {
        let spot = &*self.spot;
        let node = self.node(at.node);
        // how many of the branches go to a thread at a time
        let apart = |branches: usize| (branches * COPIES).div_ceil(self.work(at));
        match node.kind {
            KIND_ACTION => {
                let na = node.num_children as usize;
                let min = apart(na);
                if at.forks > 0 && min < na && rayon::current_num_threads() > 1 {
                    let child_at = at.next_fork();
                    (0..na)
                        .into_par_iter()
                        .with_min_len(min)
                        .for_each(|a| self.symmetrize(self.below(child_at, a), dealt));
                } else {
                    for a in 0..na {
                        self.symmetrize(self.below(at, a), dealt);
                    }
                }
            }
            KIND_CHANCE => {
                let valid = spot.perms_fixing(dealt.as_slice());
                let child = |c: u8| spot.tree.children[node.children_start as usize + c as usize];
                let (mut reps, mut copies) = (Vec::new(), Vec::new());
                for c in 0..52u8 {
                    if child(c) == SENTINEL || dealt.contains(c) {
                        continue;
                    }
                    let (rep, k) = spot.card_rep(c, &valid);
                    if c == rep {
                        reps.push(c);
                    } else {
                        copies.push((c, rep, k));
                    }
                }
                // First finish the representatives' own subtrees (no card comes
                // in those of the river), then copy them onto their twins.
                // Different branches share no node and no arena range, so all
                // of it runs in parallel.
                let min = apart(reps.len() + copies.len());
                let par = rayon::current_num_threads() > 1;
                if node.street < 2 {
                    if par && min < reps.len() {
                        let child_at = at.unforked();
                        reps.par_iter().with_min_len(min).for_each(|&c| {
                            self.symmetrize(self.below(child_at, c as usize), dealt.push(c))
                        });
                    } else {
                        for &c in &reps {
                            self.symmetrize(self.below(at, c as usize), dealt.push(c));
                        }
                    }
                }
                let copy =
                    |&(c, rep, k): &(u8, u8, usize)| self.copy_branch(child(rep), child(c), k);
                if par && min < copies.len() {
                    copies.par_iter().with_min_len(min).for_each(copy);
                } else {
                    copies.iter().for_each(copy);
                }
            }
            _ => {}
        }
    }

    /// Permutes one node's block in its own storage: permuting hands keeps
    /// the node's scale, so compressed blocks move without re-encoding.
    ///
    /// # Safety
    /// Source and destination are different nodes, and no other thread
    /// touches either (see `ArenaBuf`).
    unsafe fn permute_store(
        store: &Store,
        (src_idx, src_off): (u32, u64),
        (dst_idx, dst_off): (u32, u64),
        n: usize,
        tbl: &[u16],
    ) {
        fn permute<T: Copy>(src: &[T], dst: &mut [T], tbl: &[u16]) {
            let nh = tbl.len();
            for (s, d) in src.chunks_exact(nh).zip(dst.chunks_exact_mut(nh)) {
                for (x, &j) in d.iter_mut().zip(tbl) {
                    *x = s[j as usize];
                }
            }
        }
        match store {
            Store::F32(b) => permute(b.read_slice(src_off, n), b.slice(dst_off, n), tbl),
            Store::I16 { q, scale } => {
                permute(q.read_slice(src_off, n), q.slice(dst_off, n), tbl);
                scale.write_at(dst_idx as usize, scale.read_at(src_idx as usize));
            }
            Store::U16 { q, scale } => {
                permute(q.read_slice(src_off, n), q.slice(dst_off, n), tbl);
                scale.write_at(dst_idx as usize, scale.read_at(src_idx as usize));
            }
        }
    }

    fn copy_branch(&self, src_idx: u32, dst_idx: u32, k: usize) {
        let spot = &*self.spot;
        let src = &spot.tree.nodes[src_idx as usize];
        let dst = &spot.tree.nodes[dst_idx as usize];
        match src.kind {
            KIND_ACTION => {
                let p = src.player as usize;
                let na = src.num_children as usize;
                let tbl = &spot.hand_perm[p][k];
                let nh = tbl.len();
                let n = na * nh;
                let (from, to) = ((src_idx, src.data_offset), (dst_idx, dst.data_offset));
                unsafe {
                    Self::permute_store(&self.regrets[p], from, to, n, tbl);
                    match self.locks.get(&src_idx) {
                        // A locked source holds no sums of its own: write
                        // the lock, so the twin's average reads the same.
                        Some(l) => {
                            let mut ds = Buf::for_overwrite(n);
                            for a in 0..na {
                                for i in 0..nh {
                                    ds[a * nh + i] = l[a * nh + tbl[i] as usize];
                                }
                            }
                            self.strat[p].write_f32(dst_idx, dst.data_offset, n, &ds);
                        }
                        None => Self::permute_store(&self.strat[p], from, to, n, tbl),
                    }
                }
                for a in 0..na {
                    self.copy_branch(spot.tree.child(src, a), spot.tree.child(dst, a), k);
                }
            }
            KIND_CHANCE => {
                for x in 0..52u8 {
                    let dc = spot.tree.children[dst.children_start as usize + x as usize];
                    if dc == SENTINEL {
                        continue;
                    }
                    let sx = crate::cards::permute_card(x, &spot.suit_perms[k]);
                    let sc = spot.tree.children[src.children_start as usize + sx as usize];
                    if sc != SENTINEL {
                        self.copy_branch(sc, dc, k);
                    }
                }
            }
            _ => {}
        }
    }
}

/// How many cards can come at a chance node once three hands are out: 52
/// less the board and six hole cards, 43 for the turn and 42 for the river.
pub(crate) fn possible_cards(node: &MwNode) -> f32 {
    (44 - node.street as i32) as f32
}

#[inline]
pub(super) fn opponents_dead(p: usize, reach: &[&[f32]; NP]) -> bool {
    (0..NP).any(|o| o != p && gone(reach[o]))
}

/// No hand is left.
#[inline]
fn gone(reach: &[f32]) -> bool {
    reach.iter().all(|&x| x <= 0.0)
}

#[inline]
pub(super) fn add(out: &mut [f32], vals: &[f32]) {
    out.iter_mut().zip(vals).for_each(|(o, v)| *o += v);
}
