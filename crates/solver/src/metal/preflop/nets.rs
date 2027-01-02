//! The leaf nets on the GPU (nets.metal): from the ranges of the average
//! strategies to what the nets say of every flop they price, in the table of
//! corrections. `MetalPreflop::ask_nets` hands that to the CPU's solver, which
//! keeps it as it keeps what its own nets say (leaf_model.rs, leaf3.rs): when
//! they are due, what a check is priced with and what a finished solve is left
//! with are decided there, for both engines.
//!
//! The flops go through a net in batches, so that a big game needs hardly more
//! memory for it than a small one, and its members side by side.

use std::{
    collections::HashMap,
    ops::Range,
    sync::{Arc, LazyLock, Mutex},
};

use super::{end, Args, Op, Which};
use crate::preflop::{
    equity::NUM_CLASSES,
    leaf3::LeafNet3,
    leaf_icm::{card_inputs, pool_weight, PayoutNet, PER_SIDE},
    leafnet::{LayerRef, LeafNet, MemberRef},
    metal_plan::{self, Flop, Plan},
    PreflopConfig, PreflopSolver,
};

/// Flops a net is asked about at a time.
const BATCH: usize = 256;

/// Flops a thread of `layer` works on at once.
pub(super) const ROWS: usize = 8;

/// Threads that share a flop in `payouts`: six simdgroups.
pub(super) const PAYOUT_GROUP: usize = 192;

const _: () = assert!(PER_SIDE == 24, "SIDE in nets.metal");

/// Rows are made of whole fours.
fn fours(n: usize) -> usize {
    n.next_multiple_of(4)
}

/// Numbers a net is told about a flop, in whole fours: see nets.metal.
fn told(players: usize) -> usize {
    fours(if players == 2 { 4 } else { 3 } * NUM_CLASSES + 10)
}

/// The rows of a batch, for a net that prices so many flops.
fn space(flops: usize) -> usize {
    flops.min(BATCH).next_multiple_of(ROWS)
}

/// The nets of a game that the GPU asks.
#[derive(Default)]
pub(super) struct Nets {
    two: Option<Arc<LeafNet>>,
    three: Option<Arc<LeafNet3>>,
    payout: Option<Arc<PayoutNet>>,
}

impl Nets {
    /// None where the CPU asks them, if the game has any: under a trust dial
    /// the nets hear about the player that was read, while the ranges here are
    /// a mixture, and research settings change what a net says.
    pub fn of(s: &PreflopSolver) -> Option<Nets> {
        if s.rnr_active().is_some() || !s.leaf_can_run_on_gpu() {
            return None;
        }
        let payout = s.leaf_payout_net().map(|p| p.net.clone());
        if payout.as_ref().is_some_and(|net| layers(net).is_none()) {
            return None;
        }
        let three = s.leaf3.as_ref().filter(|leaf| !leaf.nodes.is_empty());
        Some(Nets {
            two: s.leaf_net_arc().cloned(),
            three: three.map(|leaf| leaf.net.clone()),
            payout,
        })
    }

    /// Whether these are still the nets that `s` would ask.
    pub fn are_those_of(&self, s: &PreflopSolver) -> bool {
        fn same<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
            a.as_ref().map(Arc::as_ptr) == b.as_ref().map(Arc::as_ptr)
        }
        Nets::of(s).is_some_and(|now| {
            same(&self.two, &now.two)
                && same(&self.three, &now.three)
                && same(&self.payout, &now.payout)
        })
    }

    /// What nets.metal has to know before it is compiled.
    pub fn defines(&self) -> String {
        let mut out = format!("#define ROWS {ROWS}\n");
        if let Some((width, pool)) = self.payout.as_ref().and_then(|net| layers(net)) {
            out += &format!("#define WIDTH {width}\n#define POOL {pool}\n");
        }
        out
    }

    /// What asks these nets about the flops of `s`.
    pub fn lay_out(self, s: &PreflopSolver, plan: &Plan) -> Layout {
        let mut out = Layout::default();
        let [two, three] = metal_plan::flops(s, plan);
        let counts = [two.len(), three.len()];
        let mut after = Vec::new();
        if let (Some(net), Some(payouts)) = (&self.payout, s.leaf_payout_net()) {
            let args = Args {
                p: net.members.len() as u32,
                weights: out.pack_payout(net) as u32,
                ..Args::default()
            };
            after.push((Which::Payouts, args));
            let flops = payouts.flops.iter();
            out.stakes = flops.flat_map(|flop| flop.numbers()).collect();
            out.cards = (0..NUM_CLASSES).flat_map(card).collect();
        }
        if s.cfg.card_removal {
            after.push((Which::Blocked, Args::default()));
        }
        if let Some(net) = &self.two {
            out.asked.asks[0] = out.ask(&net.member_refs(), 2, 0..counts[0], after);
        }
        if let Some(net) = &self.three {
            let flops = counts[0]..counts[0] + counts[1];
            out.asked.asks[1] = out.ask(&net.member_refs(), 3, flops, Vec::new());
        }
        out.asked.nets = self;
        out.asked.flops = [two, three].concat();
        out.asked.counts = counts;
        out.asked.folded = metal_plan::folded(s, plan);
        out
    }
}

/// The nets of a solve and what asks them.
#[derive(Default)]
pub(super) struct Asked {
    pub nets: Nets,
    /// The flops two players see, then those of three, and how many of each.
    pub flops: Vec<Flop>,
    pub counts: [usize; 2],
    /// What the seats that folded before each of them had when they did.
    pub folded: Vec<Vec<u32>>,
    /// What asks the heads-up net, and what asks the three-player net.
    pub asks: [Vec<Op>; 2],
}

/// What the nets say of every flop, laid out as the solver keeps it.
pub(super) struct Said {
    pub two: Vec<f32>,
    pub three: Vec<f32>,
    /// Of each flop, those of two players first: whether anybody gets there.
    pub reached: Vec<bool>,
}

impl Asked {
    /// What they have said, from the corrections and the weights of the reach
    /// blocks that the GPU has left.
    pub fn read(&self, corrections: &[f32], mass: &[f32]) -> Said {
        let [two, three] = self.counts;
        let over = |least: f32| move |block: &u32| mass[*block as usize] > least;
        // The CPU's walk of the tree ends where the seat that is to act never
        // gets there. So a flop behind such a seat is left out as well, though
        // the seat folds.
        let reached = |(k, flop): (usize, &Flop)| {
            let players = if k < two { 2 } else { 3 };
            let players = flop.ranges[..players].iter().all(over(1e-12));
            players && self.folded[k].iter().all(over(0.0))
        };
        let (first, second) = corrections.split_at(2 * two * NUM_CLASSES);
        let mut said = Said {
            two: first.to_vec(),
            three: second[..3 * three * NUM_CLASSES].to_vec(),
            reached: self.flops.iter().enumerate().map(reached).collect(),
        };
        let two = said.two.chunks_mut(2 * NUM_CLASSES);
        let blocks = two.chain(said.three.chunks_mut(3 * NUM_CLASSES));
        for (block, _) in blocks.zip(&said.reached).filter(|(_, reached)| !**reached) {
            block.fill(0.0);
        }
        said
    }
}

/// The nets of a solve with what the GPU needs to ask them.
#[derive(Default)]
pub(super) struct Layout {
    pub asked: Asked,
    pub weights: Vec<f32>,
    /// What the payouts make of each flop, and what the payout net is told
    /// about the cards of each class.
    pub stakes: Vec<f32>,
    pub cards: Vec<f32>,
    /// Numbers of working space, which the nets take in turn.
    pub rows: usize,
}

/// Where the kernels find a member of a net.
struct Member {
    /// How many numbers its layers take and the last one gives.
    sizes: Vec<usize>,
    /// Where the rows of these start.
    rows: Vec<usize>,
    /// Where the scales of its inputs and its layers' weights start.
    weights: Vec<usize>,
}

impl Layout {
    /// Bytes of GPU buffers.
    pub fn bytes(&self) -> u64 {
        let numbers = self.weights.len() + self.stakes.len() + self.cards.len() + self.rows;
        (4 * numbers + size_of_val(&self.asked.flops[..])) as u64
    }

    /// Add a net's weights, and say what asks it about `flops`. `after`: what
    /// is still done to its corrections.
    fn ask(
        &mut self,
        members: &[MemberRef],
        players: usize,
        flops: Range<usize>,
        after: Vec<(Which, Args)>,
    ) -> Vec<Op> {
        let steps = self.steps(members, players, space(flops.len()), after);
        let of_batch = |start: usize| {
            let count = BATCH.min(flops.end - start);
            let steps = steps.clone().into_iter();
            steps.map(move |mut step| {
                let args = &mut step.args;
                args.start = start as u32;
                if step.which == Which::Layer {
                    args.count = count.div_ceil(ROWS) as u32;
                } else {
                    (args.first, args.count) = (start as u32, count as u32);
                    args.mode = players as u32;
                }
                step
            })
        };
        flops.clone().step_by(BATCH).flat_map(of_batch).collect()
    }

    /// What a batch of `space` rows goes through.
    fn steps(
        &mut self,
        members: &[MemberRef],
        players: usize,
        space: usize,
        after: Vec<(Which, Args)>,
    ) -> Vec<Op> {
        // what the net is told comes first (see `told` in nets.metal)
        let mut next = space * told(players);
        let mut place = |row: usize| {
            next += space * row;
            next - space * row
        };
        let answer = fours(players * NUM_CLASSES);
        let answers = place(members.len() * answer);
        let place_member = |(n, m): (usize, &MemberRef)| {
            let outputs = m.layers.iter().map(|l| l.cols);
            let sizes: Vec<usize> = [m.mu.len()].into_iter().chain(outputs).map(fours).collect();
            let layers = &sizes[..sizes.len() - 1];
            let mut rows: Vec<usize> = layers.iter().map(|&row| place(row)).collect();
            rows.push(answers + n * space * answer);
            Member {
                sizes,
                rows,
                weights: self.pack(m),
            }
        };
        let members: Vec<Member> = members.iter().enumerate().map(place_member).collect();
        self.rows = self.rows.max(next);

        let step = |which, args| Op {
            which,
            args,
            barrier: false,
        };
        let mut ops = vec![step(Which::Flops, Args::default())];
        end(&mut ops);
        for m in &members {
            let args = Args {
                to: m.rows[0] as u32,
                weights: m.weights[0] as u32,
                outputs: m.sizes[0] as u32,
                ..Args::default()
            };
            ops.push(step(Which::Inputs, args));
        }
        end(&mut ops);
        let deepest = members.iter().map(|m| m.sizes.len() - 1).max();
        for depth in 0..deepest.unwrap_or(0) {
            for m in members.iter().filter(|m| depth + 1 < m.sizes.len()) {
                let args = Args {
                    mode: (depth + 2 == m.sizes.len()) as u32,
                    from: m.rows[depth] as u32,
                    to: m.rows[depth + 1] as u32,
                    weights: m.weights[depth + 1] as u32,
                    inputs: m.sizes[depth] as u32,
                    outputs: m.sizes[depth + 1] as u32,
                    ..Args::default()
                };
                ops.push(step(Which::Layer, args));
            }
            end(&mut ops);
        }
        let mean = Args {
            p: members.len() as u32,
            from: answers as u32,
            inputs: space as u32,
            ..Args::default()
        };
        for (which, args) in [(Which::Said, mean)].into_iter().chain(after) {
            ops.push(step(which, args));
            end(&mut ops);
        }
        ops
    }

    /// Add a member's weights: the mean and the deviation of its inputs, then
    /// its layers. Where each of them starts.
    fn pack(&mut self, m: &MemberRef) -> Vec<usize> {
        let to = &mut self.weights;
        let mut starts = vec![to.len()];
        pad(to, m.mu, 0.0);
        pad(to, m.sd, 1.0);
        for l in &m.layers {
            starts.push(to.len());
            pack_layer(to, l);
        }
        starts
    }

    /// Add the payout net's members, one after another. Where they start.
    fn pack_payout(&mut self, net: &PayoutNet) -> usize {
        let start = self.weights.len();
        for l in net
            .members
            .iter()
            .flat_map(|m| m.hand.iter().chain(&m.head))
        {
            let layer = LayerRef {
                rows: l.w.len() / l.cols,
                cols: l.cols,
                w: &l.w,
                b: &l.b,
            };
            pack_layer(&mut self.weights, &layer);
        }
        start
    }
}

/// Add `row` and what makes it a whole number of fours.
fn pad(to: &mut Vec<f32>, row: &[f32], with: f32) {
    to.extend_from_slice(row);
    to.resize(to.len() + fours(row.len()) - row.len(), with);
}

/// Add a layer: a row of weights for each input, the biases after the last.
fn pack_layer(to: &mut Vec<f32>, l: &LayerRef) {
    for row in l.w.chunks(l.cols) {
        pad(to, row, 0.0);
    }
    to.resize(to.len() + (fours(l.rows) - l.rows) * fours(l.cols), 0.0);
    pad(to, l.b, 0.0);
}

/// What the payout net is told about the cards of class `h`, and how much the
/// class counts in a range's mean.
fn card(h: usize) -> [f32; 8] {
    let [a, b, c, d, e, f] = card_inputs(h);
    [a, b, c, d, e, f, pool_weight(h), 0.0]
}

/// WIDTH and POOL in nets.metal, if the payout net is one that it can run.
fn layers(net: &PayoutNet) -> Option<(usize, usize)> {
    let [first, second] = &net.members.first()?.hand;
    let (width, pool) = (first.cols, second.cols);
    let alike = net.members.iter().all(|m| {
        let sizes = [&m.hand[0], &m.hand[1], &m.head[0], &m.head[1]].map(|l| l.cols);
        sizes == [width, pool, width, width]
    });
    let fits = width % 16 == 0 && width / 2 <= PAYOUT_GROUP && pool % 4 == 0;
    (alike && fits).then_some((width, pool))
}

/// What the nets of a game take on the GPU, in numbers of four bytes.
#[derive(Clone, Copy, Default)]
pub(super) struct Sizes {
    /// The heads-up net's weights and those of the three-player net, and how
    /// much each writes down for a flop on the way.
    weights: [usize; 2],
    rows: [usize; 2],
    /// The payout net's weights; 0 without one.
    payout: usize,
}

impl Sizes {
    /// Of the nets a game names, before it is built. They are read once.
    pub fn named(cfg: &PreflopConfig) -> Sizes {
        type Names = [Option<String>; 3];
        static KNOWN: LazyLock<Mutex<HashMap<Names, Sizes>>> = LazyLock::new(Mutex::default);
        let payout = cfg.icm.as_ref().and(cfg.leaf_net_icm.clone());
        let names = [cfg.leaf_net.clone(), cfg.leaf_net_3p.clone(), payout];
        let mut known = KNOWN.lock().unwrap_or_else(|p| p.into_inner());
        *known.entry(names).or_insert_with_key(Sizes::read)
    }

    /// Of a heads-up net, a three-player net and a payout net. (One that cannot
    /// be read keeps the game from being built.)
    fn read([two, three, payout]: &[Option<String>; 3]) -> Sizes {
        let mut sizes = Sizes::default();
        let mut add = |i: usize, members: Vec<MemberRef>| {
            let mut net = Layout::default();
            net.steps(&members, i + 2, 1, Vec::new());
            (sizes.weights[i], sizes.rows[i]) = (net.weights.len(), net.rows);
        };
        if let Ok(net) = LeafNet::load_named(two.as_deref()) {
            add(0, net.member_refs());
        }
        if let Some(Ok(net)) = three.as_deref().map(LeafNet3::load_shipped) {
            add(1, net.member_refs());
        }
        if let Some(Ok(net)) = payout.as_deref().map(PayoutNet::load_shipped) {
            let mut weights = Layout::default();
            weights.pack_payout(&net);
            sizes.payout = weights.weights.len();
        }
        sizes
    }

    /// Bytes of GPU buffers for so many flops of two and of three players.
    pub fn bytes(&self, flops: [usize; 2]) -> u64 {
        let asked = [0, 1].into_iter().filter(|&i| flops[i] > 0);
        let weights: usize = asked.clone().map(|i| self.weights[i]).sum();
        let rows = asked.map(|i| self.rows[i] * space(flops[i])).max();
        let payout = match self.payout {
            0 => 0,
            weights => weights + flops[0] * 2 * PER_SIDE + NUM_CLASSES * 8,
        };
        let numbers = weights + rows.unwrap_or(0) + payout;
        (4 * numbers + flops.iter().sum::<usize>() * size_of::<Flop>()) as u64
    }
}
