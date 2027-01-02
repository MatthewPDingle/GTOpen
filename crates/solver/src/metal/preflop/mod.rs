//! The Preflop Lab's solver on an Apple silicon GPU.
//!
//! The same rounds as `PreflopSolver::try_iterate`: the seats learn in turn,
//! each against what the ones before it have just changed, then everything is
//! discounted. `plan.rs` lays the game out, `kernels.metal` does the sums. A
//! game that is too big is refused when the engine is made, so that the caller
//! solves on the CPU; nothing is approximated.
//!
//! After a seat has learned only its own reaches have moved, so a round goes
//! down the tree once in all.
//!
//! The leaf nets are asked here as well (`nets.rs`), but the CPU's solver keeps
//! what they say, as it does without a GPU: `ask_nets` hands it over and
//! `upload_leaf_corr` brings back what the pots are priced with. Where the nets
//! have no room, or a trust dial is on, the solver asks them itself. That takes
//! as long as some of the GPU's rounds, so the app has it done every
//! `REFRESH_EVERY_APART` rounds only, and not every `REFRESH_EVERY`.

mod nets;
#[cfg(test)]
mod nets_tests;
#[cfg(test)]
mod seven_deuce_tests;
mod size;

use std::sync::atomic::{AtomicBool, Ordering};

use rayon::prelude::*;

pub use self::size::{copy_to_come, most, need_of, policy_bytes, refused, worthwhile};
use self::{
    nets::{Asked, Layout, Nets, Said, PAYOUT_GROUP, ROWS},
    size::TABLES,
};
use super::{
    device::{Buf, Device, Encoder, Kernel, Pending},
    gone, room_beside,
};
use crate::preflop::{
    equity::{class_index, class_prob, NUM_CLASSES},
    metal_plan::{self, Blocks, DeckTables, Equities, Plan, Price, Span, ThreeTables, LANES},
    multiway::SAMPLES,
    rnr::PfTrustReadout,
    sample_window::{share, window_index, LEARN_SEED, WINDOW_STEP},
    PreflopSolver,
};

/// The kernels, with the number they share with `plan.rs`, the one for a prize
/// for 7-2 in a game that has it, and those of the leaf nets for a game that has
/// some to ask.
fn source(s: &PreflopSolver, nets: Option<&Nets>) -> String {
    let most = metal_plan::MOST_CHOICES;
    let mut source = format!(
        "#define MOST {most}\n#line 1\n{}",
        include_str!("kernels.metal")
    );
    if s.seven_deuce.is_some() {
        let [offsuit, suited] = [false, true].map(|suited| class_index(5, 0, suited));
        source += &format!("#define OFFSUIT {offsuit}u\n#define SUITED {suited}u\n#line 1\n");
        source += include_str!("seven_deuce.metal");
    }
    if let Some(nets) = nets {
        source += &nets.defines();
        source += "#line 1\n";
        source += include_str!("nets.metal");
    }
    source
}

/// Threads that share the entries of a work list.
const GROUP: usize = 256;

/// Threads that share a pot of the coupled deck, and those that share a prize:
/// six simdgroups and one, as the kernels expect.
const DECK_GROUP: usize = 192;
const PRIZE_GROUP: usize = 32;

/// The pots of three a threadgroup prices, its threads (eight simdgroups), and
/// the bytes they share: working space for each simdgroup, then what every
/// class wins.
const EXACT_POTS: usize = 16;
const EXACT_GROUP: usize = 8 * LANES;
const EXACT_SHARED: usize = 4 * (8 * 560 + EXACT_POTS * 192);

/// Work in one command buffer, in nanoseconds of an M1 Max (`Which::cost`).
/// The smallest Apple GPU takes four to five times as long.
const BUFFER_WORK: u64 = 40_000_000;

/// Every sample.
const ALL_SAMPLES: u32 = SAMPLES as u32;
/// The same in runs of `LANES`; the windows start at each of those.
const EVERY_RUN: (u32, u32) = (0, ALL_SAMPLES / LANES as u32);
const _: () = assert!(WINDOW_STEP == LANES);

/// Command buffers in flight before the caller waits for the oldest: enough
/// to keep the GPU busy, few enough for STOP to act at once.
const MAX_PENDING: usize = 3;

/// Field for field `Tables` in kernels.metal: GPU addresses, then numbers.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Tables {
    nodes: u64,
    read_nodes: u64,
    sources: u64,
    kid_slots: u64,
    lists: u64,
    items: u64,
    leaves: u64,
    terms: u64,
    prizes: u64,
    prize_items: u64,
    masks: u64,
    winners: u64,
    changes: u64,
    forced: u64,
    model: u64,
    plain: u64,
    even: u64,
    ties: u64,
    deals: u64,
    base: u64,
    order: u64,
    places: u64,
    others: u64,
    core: u64,
    hero: u64,
    told_apart: u64,
    corrections: u64,
    reads: u64,
    reach: u64,
    mass: u64,
    ranks: u64,
    matchups: u64,
    legal: u64,
    tie_rows: u64,
    regrets: u64,
    sums: u64,
    values: u64,
    roots: u64,
    flops: u64,
    weights: u64,
    stakes: u64,
    cards: u64,
    rows: u64,
    sevens: u64,
    beats: u64,
    own_rows: u64,
    fits: u64,
    low: f32,
    high: f32,
    seats: u32,
    blockers: u32,
    folded: u32,
    blocks: u32,
    trust: f32,
    arena: u32,
    amounts: [f32; 2],
}

/// `Args` in kernels.metal.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
struct Args {
    first: u32,
    count: u32,
    p: u32,
    mode: u32,
    add: u32,
    pos: f32,
    neg: f32,
    sums: f32,
    batch: u32,
    batches: u32,
    start: u32,
    from: u32,
    to: u32,
    weights: u32,
    inputs: u32,
    outputs: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Which {
    Down,
    Masses,
    Ranks,
    Matchups,
    /// What the cards of the other seats do to each other, those that folded too.
    Fits,
    Prizes,
    HeadsUp,
    Product,
    Split,
    /// By the number of opponents.
    Deck(u8),
    Exact,
    Leaves,
    /// What a prize for 7-2 adds to the leaves.
    SevenDeuce,
    Sum,
    Own,
    Discount,
    Root,
    // The leaf nets', in the order they run (nets.metal).
    Flops,
    Inputs,
    Layer,
    Said,
    Payouts,
    Blocked,
}

impl Which {
    const ALL: [Which; 29] = [
        Which::Down,
        Which::Masses,
        Which::Ranks,
        Which::Matchups,
        Which::Fits,
        Which::Prizes,
        Which::HeadsUp,
        Which::Product,
        Which::Split,
        Which::Exact,
        Which::Leaves,
        Which::SevenDeuce,
        Which::Sum,
        Which::Own,
        Which::Discount,
        Which::Root,
        Which::Deck(2),
        Which::Deck(3),
        Which::Deck(4),
        Which::Deck(5),
        Which::Deck(6),
        Which::Deck(7),
        Which::Deck(8),
        Which::Flops,
        Which::Inputs,
        Which::Layer,
        Which::Said,
        Which::Payouts,
        Which::Blocked,
    ];

    fn index(self) -> usize {
        Which::ALL.iter().position(|&w| w == self).unwrap()
    }

    /// Whether it is in nets.metal, which only a game with leaf nets needs.
    fn of_nets(self) -> bool {
        use Which::*;
        matches!(self, Flops | Inputs | Layer | Said | Payouts | Blocked)
    }

    fn name(self) -> &'static str {
        match self {
            Which::Down => "down",
            Which::Masses => "masses",
            Which::Ranks => "ranks",
            Which::Matchups => "matchups",
            Which::Fits => "fits",
            Which::Prizes => "prizes",
            Which::HeadsUp => "heads_up",
            Which::Product => "product",
            Which::Split => "split",
            Which::Exact => "exact",
            Which::Leaves => "leaves",
            Which::SevenDeuce => "seven_deuce",
            Which::Sum => "up_sum",
            Which::Own => "up_own",
            Which::Discount => "discount",
            Which::Root => "root",
            Which::Flops => "flops",
            Which::Inputs => "inputs",
            Which::Layer => "layer",
            Which::Said => "said",
            Which::Payouts => "payouts",
            Which::Blocked => "blocked",
            Which::Deck(n) => [
                "deck_2", "deck_3", "deck_4", "deck_5", "deck_6", "deck_7", "deck_8",
            ][n as usize - 2],
        }
    }

    fn group(self) -> usize {
        match self {
            Which::Deck(_) => DECK_GROUP,
            Which::Exact => EXACT_GROUP,
            Which::Prizes | Which::SevenDeuce => PRIZE_GROUP,
            Which::Payouts => PAYOUT_GROUP,
            _ => GROUP,
        }
    }

    /// Threads for each entry of the work list.
    fn threads(self, args: &Args) -> usize {
        match self {
            Which::Masses | Which::Fits => 1,
            Which::Ranks => 13,
            Which::Deck(_) => DECK_GROUP,
            Which::Prizes | Which::SevenDeuce => PRIZE_GROUP,
            Which::Exact => EXACT_GROUP / EXACT_POTS,
            Which::Flops | Which::Said | Which::Blocked => args.mode as usize * NUM_CLASSES,
            Which::Inputs => args.outputs as usize,
            Which::Layer => args.outputs as usize / 4,
            Which::Payouts => PAYOUT_GROUP,
            _ => NUM_CLASSES,
        }
    }

    /// Nanoseconds an entry takes on an M1 Max, to cut command buffers; a pot
    /// of the coupled deck on `runs` runs of its samples.
    fn cost(self, runs: u64, args: &Args) -> u64 {
        match self {
            Which::Deck(n) => {
                let every = [2000, 3500, 4500, 7500, 9000, 12000, 15000][n as usize - 2];
                every * (runs + 1) / (EVERY_RUN.1 as u64 + 1)
            }
            Which::Exact => 70,
            Which::HeadsUp | Which::Product | Which::Split | Which::Matchups => 300,
            Which::Leaves | Which::Own => 60,
            Which::SevenDeuce => 100,
            Which::Flops | Which::Blocked => 1000,
            Which::Layer => (ROWS as u32 * args.inputs * args.outputs / 1000).max(1) as u64,
            Which::Payouts => 15000,
            _ => 30,
        }
    }

    /// Bytes of threadgroup memory, by index.
    fn shared(self, rooms: usize) -> Vec<usize> {
        let each = match self {
            Which::Deck(2) => 8,
            Which::Deck(3 | 4) => 16,
            Which::Deck(_) => 32,
            // how often each of nine seats beats each, and the seat's values
            Which::Prizes => return vec![81 * 4, 20 * 4],
            // the odds against both 7-2 with each of nine seats
            Which::SevenDeuce => return vec![9 * 2 * 4],
            Which::Exact => return vec![EXACT_SHARED],
            _ => return Vec::new(),
        };
        let parts = DECK_GROUP * each;
        vec![(NUM_CLASSES + 1) * each, rooms * 4, parts, parts]
    }
}

/// One dispatch over a span of a work list.
#[derive(Clone, Copy, Debug)]
struct Op {
    which: Which,
    args: Args,
    /// What comes after may read what this one (and those before) wrote.
    barrier: bool,
}

/// A seat's pass, in the order of its phases.
struct Pass {
    seat: usize,
    /// Pots and leaves: they read reaches and write the leaves' values, and
    /// nothing else that lasts.
    price: Vec<Op>,
    /// The values up to the root, and the seat's update.
    learn: Vec<Op>,
    /// The seat's new reaches.
    down: Vec<Op>,
}

/// No version of the solver's corrections: they are to be taken over again.
const UNKNOWN: (u32, u32) = (u32::MAX, u32::MAX);

/// Which strategies the reaches in GPU memory belong to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reaches {
    None,
    Current,
    Average,
}

/// The trust dial of HERO mode: how much, whose, and on which seats.
struct Dial {
    trust: f32,
    hero: usize,
    seats: Vec<usize>,
    /// HERO's value against the averages.
    readout: Vec<Op>,
}

pub struct MetalPreflop {
    device: Device,
    /// By `Which::index`: None for one that this game does without.
    kernels: Vec<Option<Kernel>>,
    /// The tables, kept alive for the addresses in `tables`.
    fixed: Vec<Buf>,
    regrets: Buf,
    sums: Buf,
    corrections: Buf,
    /// The weight of each reach block.
    mass: Buf,
    /// Values at the root: `2 * p` seat p's best response, `2 * p + 1` its
    /// average, `2 * seats + p` its average as the player it was read as.
    roots: Buf,
    work: Vec<Buf>,
    tables: Tables,
    /// Places in a `deck` kernel's table of shares.
    rooms: usize,
    seats: usize,
    /// The game's own arenas; the learners' under a trust dial come behind.
    arena_len: usize,
    dial: Option<Dial>,
    /// The seats that learn, in turn.
    passes: Vec<Pass>,
    /// Everybody's reaches, for the current and for the average strategies.
    all_down: [Vec<Op>; 2],
    discount: Vec<Op>,
    /// The check, once the averages' reaches are there.
    evaluation: Vec<Op>,
    reaches: Reaches,
    /// The leaf nets, where they are asked here.
    nets: Option<Asked>,
    corrections_version: (u32, u32),
    /// Samples a learning pass prices the sampled pots on (sample_steps.rs).
    learning: u32,
    /// The runs of `LANES` samples that what is queued now reads: the first and
    /// how many.
    window: (u32, u32),
    /// The command buffer being filled and the work it still has room for.
    open: Option<(Encoder, u64)>,
    pending: Vec<Pending>,
    /// A command buffer failed: what the arenas hold is not a solve any more.
    failed: Option<String>,
    bytes: u64,
}

impl MetalPreflop {
    pub fn new(s: &PreflopSolver) -> Result<MetalPreflop, String> {
        MetalPreflop::with_budget(s, u64::MAX)
    }

    /// The solver of a solve in the app: as `new`, within the memory that is
    /// free now or in a moment, less what the CPU's copy will still take of it.
    pub fn for_solve(s: &PreflopSolver) -> Result<MetalPreflop, String> {
        let copy = copy_to_come(s);
        MetalPreflop::within(s, |need| room_beside(copy, need))
    }

    /// Refuses a game that needs more than `budget` bytes of GPU buffers, or
    /// more than macOS recommends for this machine.
    pub fn with_budget(s: &PreflopSolver, budget: u64) -> Result<MetalPreflop, String> {
        MetalPreflop::within(s, |_| Some(budget))
    }

    /// `room`: how many bytes the solve may take, given how many it needs.
    fn within(
        s: &PreflopSolver,
        room: impl FnOnce(u64) -> Option<u64>,
    ) -> Result<MetalPreflop, String> {
        let nets = Nets::of(s);
        let device = Device::open(&source(s, nets.as_ref()))?;
        let plan = Plan::new(s)?;
        let bytes = bytes_of(s, &plan);
        let nets = nets.map(|nets| nets.lay_out(s, &plan));
        let extra = nets.as_ref().map_or(0, Layout::bytes);
        let room = room(bytes + extra)
            .ok_or("no Apple silicon GPU")?
            .min(device.working_set());
        if bytes > room {
            return Err(format!(
                "the game needs {} MB of GPU memory, {} MB may be used",
                bytes / 1_000_000,
                room / 1_000_000
            ));
        }
        // (the CPU asks the nets of a game that only fits without them)
        let nets = nets.filter(|_| bytes + extra <= room);
        MetalPreflop::build(device, s, &plan, nets)
    }

    fn build(
        device: Device,
        s: &PreflopSolver,
        plan: &Plan,
        nets: Option<Layout>,
    ) -> Result<MetalPreflop, String> {
        let asks: Vec<Which> = nets
            .iter()
            .flat_map(|nets| nets.asked.asks.iter().flatten())
            .map(|op| op.which)
            .collect();
        let prize = s.seven_deuce.as_deref();
        let mut kernels = Vec::new();
        for w in &Which::ALL {
            let wanted = match w {
                Which::SevenDeuce => prize.is_some(),
                _ => !w.of_nets() || asks.contains(w),
            };
            let kernel = wanted.then(|| device.kernel(w.name(), w.group()));
            kernels.push(match kernel {
                Some(Err(_)) if w.of_nets() => None,
                kernel => kernel.transpose()?,
            });
        }
        let eq = Equities::new(s);
        let deck = match &s.multiway {
            Some(deck) => DeckTables::new(deck),
            None => DeckTables::default(),
        };
        let three = s.three_way.map(ThreeTables::new).unwrap_or_default();
        // what the kernels that share their work take for granted, where the
        // game has any for them
        let shares = |w: &&Which| match w {
            Which::Deck(_) => s.multiway.is_some(),
            Which::Exact => s.three_way.is_some(),
            Which::Prizes => s.icm.is_some(),
            Which::SevenDeuce => prize.is_some(),
            _ => false,
        };
        let fits = |w: &Which| {
            let shared: usize = w.shared(deck.rooms).iter().sum();
            let right = |k: &Kernel| (k.lanes(), k.group()) == (LANES, w.group());
            kernels[w.index()].as_ref().is_some_and(right) && shared <= device.group_memory()
        };
        if !Which::ALL.iter().filter(shares).all(fits) {
            return Err("this GPU runs too few threads side by side".into());
        }
        // (where only the nets are too much for it, the CPU asks them)
        let runs = |w: &Which| match w {
            Which::Payouts => fits(w),
            _ => kernels[w.index()].is_some(),
        };
        let nets = nets.filter(|_| asks.iter().all(runs));
        let asks_nets = nets.is_some();
        let nets = nets.unwrap_or_default();

        let trust = plan.trust.as_ref();
        let (regrets, sums) = metal_plan::arenas(s);
        let arena_len = regrets.len();
        let arena = |own: &[f32], learners: Option<&Vec<f32>>| -> Result<Buf, String> {
            let learners = learners.map_or(&[][..], |l| l);
            let buf = device.zeroed::<f32>(own.len() + learners.len())?;
            // SAFETY: the buffer is new.
            unsafe {
                buf.part(0, own.len()).copy_from_slice(own);
                buf.part(own.len(), learners.len())
                    .copy_from_slice(learners);
            }
            Ok(buf)
        };
        let regrets = arena(regrets, trust.map(|t| &t.regrets))?;
        let sums = arena(sums, trust.map(|t| &t.sums))?;
        let corrections = device.zeroed::<f32>(plan.corrections * NUM_CLASSES)?;
        let roots = device.zeroed::<f32>(3 * plan.seats * NUM_CLASSES)?;
        let reach = device.zeroed::<f32>(plan.reach_blocks * NUM_CLASSES + learners_of(plan))?;
        // SAFETY: the buffer is new.
        let at_root = unsafe { reach.part::<f32>(0, plan.seats * NUM_CLASSES) };
        for (i, x) in at_root.iter_mut().enumerate() {
            *x = class_prob(i % NUM_CLASSES);
        }
        let mass = device.zeroed::<f32>(plan.reach_blocks)?;
        let ranks = device.zeroed::<f32>(ranks_of(s, plan))?;
        let matchups = device.zeroed::<f32>(matchups_of(s, plan))?;
        let values = device.zeroed::<f32>(plan.value_blocks * NUM_CLASSES)?;
        let fits = device.zeroed::<f32>(fits_of(s, plan))?;
        let rows = device.zeroed::<f32>(nets.rows)?;
        let items = device.upload(&plan.items)?;
        let leaves = device.upload(&plan.leaves)?;

        let mut fixed: Vec<Buf> = Vec::new();
        let mut put = |b: Result<Buf, String>| -> Result<u64, String> {
            fixed.push(b?);
            Ok(fixed.last().unwrap().address())
        };
        let nodes = put(device.upload(&plan.nodes))?;
        let read_nodes = match trust {
            Some(t) => put(device.upload(&t.as_read))?,
            None => nodes,
        };
        let mut tables = Tables {
            nodes,
            read_nodes,
            sources: put(device.upload(&plan.sources))?,
            kid_slots: put(device.upload(&plan.kid_slots))?,
            lists: put(device.upload(&plan.lists))?,
            items: items.address(),
            leaves: leaves.address(),
            terms: put(device.upload(&plan.terms))?,
            prizes: put(device.upload(&plan.prizes))?,
            prize_items: put(device.upload(&plan.prize_items))?,
            masks: put(device.upload(&plan.masks))?,
            winners: put(device.upload(&plan.winners))?,
            changes: put(device.upload(&plan.changes))?,
            forced: put(device.upload(&plan.forced))?,
            model: put(device.upload(&eq.model))?,
            plain: put(device.upload(&eq.plain))?,
            even: put(device.upload(&eq.even))?,
            ties: put(device.upload(&eq.ties))?,
            deals: put(device.upload(&eq.deals))?,
            base: put(device.upload(&eq.base))?,
            order: put(device.upload(&deck.order))?,
            places: put(device.upload(&deck.places))?,
            others: put(device.upload(&three.others))?,
            core: put(device.upload(&three.core))?,
            hero: put(device.upload(&three.hero))?,
            told_apart: put(device.upload(&three.told_apart))?,
            corrections: corrections.address(),
            reads: put(device.upload(trust.map_or(&[][..], |t| &t.reads)))?,
            reach: reach.address(),
            mass: mass.address(),
            ranks: ranks.address(),
            matchups: matchups.address(),
            legal: matchups.address() + 4 * (rows_of(s, plan) * NUM_CLASSES) as u64,
            tie_rows: put(device.upload(&plan.tie_rows))?,
            regrets: regrets.address(),
            sums: sums.address(),
            values: values.address(),
            roots: roots.address(),
            flops: put(device.upload(&nets.asked.flops))?,
            weights: put(device.upload(&nets.weights))?,
            stakes: put(device.upload(&nets.stakes))?,
            cards: put(device.upload(&nets.cards))?,
            rows: rows.address(),
            fits: fits.address(),
            low: eq.clip.0,
            high: eq.clip.1,
            seats: plan.seats as u32,
            blockers: s.cfg.card_removal as u32,
            folded: s.cfg.folded_cards as u32,
            blocks: plan.reach_blocks as u32,
            trust: trust.map_or(1.0, |t| t.trust),
            arena: arena_len as u32,
            ..Tables::default()
        };
        if let Some(prize) = prize {
            // (0 for suited 7-2 where that wins nothing)
            let beats = |k: usize| prize.beats.get(k).copied().unwrap_or(0.0);
            let beats: Vec<_> = (0..NUM_CLASSES)
                .map(|h| [beats(h), beats(NUM_CLASSES + h)])
                .collect();
            tables.sevens = put(device.upload(&plan.sevens))?;
            tables.beats = put(device.upload(&beats))?;
            tables.own_rows = put(device.upload(&plan.own_rows))?;
            tables.amounts[..prize.classes.len()].fill(prize.amount);
        }

        let schedule = Schedule {
            plan,
            blockers: s.cfg.card_removal,
            folded_cards: s.cfg.folded_cards,
            prize: prize.is_some(),
        };
        let learners: Vec<usize> = match trust {
            Some(t) => [&[t.hero][..], &t.seats].concat(),
            None => (0..plan.seats).filter(|&p| !s.seat_static(p)).collect(),
        };
        let mut gpu = MetalPreflop {
            kernels,
            fixed,
            regrets,
            sums,
            corrections,
            mass,
            roots,
            work: vec![reach, ranks, matchups, values, items, leaves, rows, fits],
            tables,
            rooms: deck.rooms,
            seats: plan.seats,
            arena_len,
            dial: trust.map(|t| Dial {
                trust: t.trust,
                hero: t.hero,
                seats: t.seats.clone(),
                readout: schedule.readout(t.hero),
            }),
            passes: learners.into_iter().map(|p| schedule.pass(p)).collect(),
            all_down: [0, 1].map(|mode| schedule.all_down(mode)),
            discount: schedule.discount(),
            evaluation: schedule.evaluation(s),
            reaches: Reaches::None,
            bytes: bytes_of(s, plan) + nets.bytes(),
            nets: asks_nets.then_some(nets.asked),
            corrections_version: UNKNOWN,
            learning: ALL_SAMPLES,
            window: EVERY_RUN,
            open: None,
            pending: Vec::new(),
            failed: None,
            device,
        };
        gpu.upload_leaf_corr(s)?;
        gpu.run(&schedule.settled(), None)?;
        Ok(gpu)
    }

    /// Bytes of GPU buffers the solve holds.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Learn on `samples` of the 1,024 a pass from the next round on, the same
    /// ones as a card (sample_window.rs). Every check reads all of them.
    pub fn learn_on(&mut self, samples: u32) -> Result<(), String> {
        if samples != ALL_SAMPLES {
            share(samples)?;
        }
        self.learning = samples;
        Ok(())
    }

    /// Whether the game has pots on the sample deals, so that it matters how many
    /// of them a round reads.
    pub fn reads_samples(&self) -> bool {
        let mut ops = self.passes.iter().flat_map(|pass| &pass.price);
        ops.any(|op| matches!(op.which, Which::Deck(_)))
    }

    /// Samples a learning pass reads.
    pub fn learning_samples(&self) -> u32 {
        self.learning
    }

    /// Whether the leaf nets of `s` run here, so that a refresh costs less than
    /// a round (`REFRESH_EVERY`; else `REFRESH_EVERY_APART`).
    pub fn runs_the_nets(&self, s: &PreflopSolver) -> bool {
        let asked = self.nets.as_ref();
        asked.is_some_and(|asked| asked.nets.are_those_of(s))
    }

    /// One round on `s`'s count, with what `PreflopSolver::try_iterate` does
    /// after it: where the leaf nets are due, they see the averages as they
    /// are now and price the rounds from here on.
    pub fn iterate(
        &mut self,
        s: &mut PreflopSolver,
        stop: Option<&AtomicBool>,
    ) -> Result<bool, String> {
        let done = self.try_iterate(&mut s.iteration, stop)?;
        if done {
            self.refresh_leaves(s, s.iteration)?;
        }
        Ok(done)
    }

    /// Ask the leaf nets if they are due after round `iteration`, which was the
    /// last, and price with what they say from here on, as `s` does. True when
    /// `s` had to ask them: it then has that round's strategies too.
    pub fn refresh_leaves(
        &mut self,
        s: &mut PreflopSolver,
        iteration: u32,
    ) -> Result<bool, String> {
        let two = s.leaf_refresh_due(iteration);
        let three = s.leaf3_refresh_due(iteration);
        if !two && !three {
            return Ok(false);
        }
        if self.runs_the_nets(s) {
            let said = self.ask_nets([two, three])?;
            if two {
                s.leaf_take_refresh(said.two, iteration, &said.reached);
            }
            if three {
                s.leaf3_apply_gpu_snapshot(said.three, Some(iteration));
            }
            self.upload_leaf_corr(s)?;
            return Ok(false);
        }
        self.sync_to_cpu(s)?;
        s.iteration = iteration;
        if two {
            s.refresh_leaf_values();
        }
        if three {
            s.refresh_leaf3_values();
        }
        self.upload_leaf_corr(s)?;
        Ok(true)
    }

    /// Before a check of the strategies that `s` has as well:
    /// `PreflopSolver::leaf_measure_begin`, with the net asked here.
    pub fn leaf_measure_begin(&mut self, s: &mut PreflopSolver) -> Result<(), String> {
        self.bring_latest(s, [true, false])?;
        s.leaf_measure_begin();
        self.upload_leaf_corr(s)
    }

    /// When a solve ends with the strategies that `s` has as well:
    /// `PreflopSolver::leaf_settle`, with the nets asked here. (Should that
    /// fail, `s` asks them itself.)
    pub fn leaf_settle(&mut self, s: &mut PreflopSolver) {
        let _ = self.bring_latest(s, [true, true]);
        s.leaf_settle(false);
    }

    /// Give `s` what the nets say of its strategies, which are those here,
    /// where it does not know that yet.
    fn bring_latest(&mut self, s: &mut PreflopSolver, which: [bool; 2]) -> Result<(), String> {
        let two = which[0] && s.leaf_values_stale();
        let three = which[1] && s.leaf3_values_stale();
        if !(two || three) || !self.runs_the_nets(s) {
            return Ok(());
        }
        let said = self.ask_nets([two, three])?;
        if two {
            s.leaf_take_latest(said.two, s.iteration);
        }
        if three {
            s.leaf3_apply_gpu_snapshot(said.three, Some(s.iteration));
        }
        Ok(())
    }

    /// Ask the heads-up net, the three-player net or both about the average
    /// strategies as they are. (Of the other there is nothing new.) What they
    /// say takes the place of the corrections here until the solver's are taken
    /// over again.
    fn ask_nets(&mut self, which: [bool; 2]) -> Result<Said, String> {
        const NONE: &str = "the leaf nets are not on the GPU";
        let asked = self.nets.as_ref().ok_or(NONE)?;
        let wanted = asked.asks.iter().zip(which).filter(|(_, ask)| *ask);
        let ops: Vec<Op> = wanted.flat_map(|(ops, _)| ops.clone()).collect();
        self.corrections_version = UNKNOWN;
        self.go_down(Reaches::Average, None)?;
        self.run(&ops, None)?;
        self.synchronize()?;

        // SAFETY: nothing is queued any more.
        let (corrections, mass) = unsafe { (self.corrections.slice(), self.mass.slice()) };
        let asked = self.nets.as_ref().ok_or(NONE)?;
        Ok(asked.read(corrections, mass))
    }

    /// Everybody's reaches for the current or the average strategies, unless
    /// they are there. False when `stop` was raised on the way.
    fn go_down(&mut self, to: Reaches, stop: Option<&AtomicBool>) -> Result<bool, String> {
        if self.reaches == to {
            return Ok(true);
        }
        self.reaches = Reaches::None;
        let mode = (to == Reaches::Average) as usize;
        let down = std::mem::take(&mut self.all_down[mode]);
        let done = self.run(&down, stop);
        self.all_down[mode] = down;
        if done == Ok(true) {
            self.reaches = to;
        }
        done
    }

    /// One round, as `PreflopSolver::try_iterate`; `iteration` counts the
    /// rounds and is the caller's. False when `stop` was raised on the way: the
    /// count and the discounts are as before, and the seats that were done
    /// keep their updates. The round may still be under way when this returns.
    pub fn try_iterate(
        &mut self,
        iteration: &mut u32,
        stop: Option<&AtomicBool>,
    ) -> Result<bool, String> {
        let stopped = || stop.is_some_and(|f| f.load(Ordering::Relaxed));
        self.go_down(Reaches::Current, None)?;
        let passes = std::mem::take(&mut self.passes);
        let mut whole = Ok(true);
        for pass in &passes {
            if stopped() {
                whole = Ok(false);
                break;
            }
            if self.learning < ALL_SAMPLES {
                let samples = self.learning as usize;
                let first = window_index(LEARN_SEED, samples, *iteration, pass.seat as i32);
                self.window = (first as u32, (samples / LANES) as u32);
            }
            whole = self.run(&pass.price, stop);
            self.window = EVERY_RUN;
            if !matches!(whole, Ok(true)) {
                break;
            }
            whole = self
                .run(&pass.learn, None)
                .and_then(|_| self.run(&pass.down, None));
            if whole.is_err() {
                break;
            }
        }
        self.passes = passes;
        if !whole? || stopped() {
            self.synchronize()?;
            return Ok(false);
        }
        *iteration += 1;
        let t = *iteration as f64;
        let mut discount = self.discount.clone();
        for op in &mut discount {
            op.args.pos = (t.powf(1.5) / (t.powf(1.5) + 1.0)) as f32;
            op.args.neg = 0.5;
            op.args.sums = (t / (t + 1.0)).powi(2) as f32;
        }
        self.run(&discount, None)?;
        self.flush()?;
        Ok(true)
    }

    /// Each seat's best-response gap and value under the average strategies,
    /// as `PreflopSolver::gaps_and_evs`.
    pub fn gaps_and_evs(&mut self) -> Result<(Vec<f64>, Vec<f64>), String> {
        self.check(None)?.ok_or("stopped".into())
    }

    /// `gaps_and_evs`, or None when `stop` was raised on the way.
    #[allow(clippy::type_complexity)]
    pub fn check(
        &mut self,
        stop: Option<&AtomicBool>,
    ) -> Result<Option<(Vec<f64>, Vec<f64>)>, String> {
        let mut done = self.go_down(Reaches::Average, stop)?;
        if done {
            let ops = std::mem::take(&mut self.evaluation);
            let measured = self.run(&ops, stop);
            self.evaluation = ops;
            done = measured?;
        }
        self.synchronize()?;
        if !done {
            return Ok(None);
        }
        let dial = self.dial.as_ref();
        let of_seats = (0..self.seats)
            .map(|p| {
                let (best, average) = (self.root(2 * p), self.root(2 * p + 1));
                let gap = best.iter().zip(average).enumerate();
                let gap = gap.map(|(h, (b, a))| class_prob(h) as f64 * (b - a) as f64);
                let mut ev = value(average);
                if let Some(d) = dial.filter(|d| d.seats.contains(&p)) {
                    // its gap is that of the one who learns
                    let trust = d.trust as f64;
                    ev = trust * value(self.root(2 * self.seats + p)) + (1.0 - trust) * ev;
                }
                (gap.sum::<f64>(), ev)
            })
            .unzip();
        Ok(Some(of_seats))
    }

    /// HERO's value if the reads are right, at the dial, and if they are wrong;
    /// None without a trust dial.
    pub fn trust_readout(&mut self) -> Option<Result<PfTrustReadout, String>> {
        let mut dial = self.dial.take()?;
        let ops = std::mem::take(&mut dial.readout);
        let mut values = Vec::new();
        self.reaches = Reaches::None;
        for trust in [1.0, dial.trust, 0.0] {
            // (the tables go into a command buffer when it is made)
            let value = self.synchronize().and_then(|_| {
                self.tables.trust = trust;
                self.run(&ops, None)?;
                self.synchronize()?;
                Ok(value(self.root(2 * dial.hero + 1)))
            });
            values.push(value);
        }
        self.tables.trust = dial.trust;
        dial.readout = ops;
        let readout = values.into_iter().collect::<Result<Vec<_>, _>>();
        let readout = readout.map(|v| PfTrustReadout {
            trust: dial.trust as f64,
            hero: dial.hero,
            seats: dial.seats.clone(),
            hero_ev_vs_read: v[0],
            hero_ev_vs_mixture: v[1],
            hero_ev_vs_adapting: v[2],
        });
        self.dial = Some(dial);
        Some(readout)
    }

    /// Values at the root (see `roots`), once nothing is queued any more.
    fn root(&self, i: usize) -> &[f32] {
        // SAFETY: the callers have waited for everything.
        let roots = unsafe { self.roots.slice::<f32>() };
        &roots[i * NUM_CLASSES..][..NUM_CLASSES]
    }

    /// Copy regrets and sums into the CPU's solver; its count of rounds is
    /// the caller's to set.
    pub fn sync_to_cpu(&mut self, s: &mut PreflopSolver) -> Result<(), String> {
        self.synchronize()?;
        const CHANGED: &str = "the game changed under the GPU engine";
        // SAFETY: nothing is queued any more.
        let (regrets, sums) = unsafe { (self.regrets.slice(), self.sums.slice()) };
        let (regrets, learned) = regrets.split_at(self.arena_len);
        let (sums, played) = sums.split_at(self.arena_len);
        let to = metal_plan::arenas_mut(s);
        if to.0.len() != self.arena_len {
            return Err(CHANGED.into());
        }
        copy(to.0, regrets);
        copy(to.1, sums);
        if let Some(dial) = &self.dial {
            let to = metal_plan::learners_mut(s, dial.hero, &dial.seats).ok_or(CHANGED)?;
            copy(to.0, learned);
            copy(to.1, played);
        }
        Ok(())
    }

    /// Take over the leaf nets' corrections if they have changed since the
    /// last time (`refresh_leaf_values`, `leaf_measure_begin` and the like).
    pub fn upload_leaf_corr(&mut self, s: &PreflopSolver) -> Result<(), String> {
        let version = metal_plan::corrections_version(s);
        if version == self.corrections_version {
            return Ok(());
        }
        self.synchronize()?;
        // SAFETY: nothing is queued any more.
        let to = unsafe {
            self.corrections
                .part::<f32>(0, self.corrections.len::<f32>())
        };
        metal_plan::corrections(s, to);
        self.corrections_version = version;
        Ok(())
    }

    /// From here on the CPU's solver asks the leaf nets, as in a game that only
    /// fits without them (tests, the bench).
    #[doc(hidden)]
    pub fn leave_nets_to_cpu(&mut self) {
        self.nets = None;
    }

    /// Every later call fails, as after an error of the GPU (tests).
    #[doc(hidden)]
    pub fn fail(&mut self, why: &str) {
        self.failed = Some(why.into());
    }

    /// Wait for everything queued.
    pub fn synchronize(&mut self) -> Result<(), String> {
        self.flush()?;
        self.wait_for(0)
    }

    /// Wait until `left` command buffers are in flight. After a failure every
    /// later call fails too, so no half round ever reaches the CPU's solver.
    fn wait_for(&mut self, left: usize) -> Result<(), String> {
        while self.pending.len() > left {
            if let Err(e) = self.pending.remove(0).wait() {
                self.failed.get_or_insert(e);
            }
        }
        self.failed.clone().map_or(Ok(()), Err)
    }

    /// Send what has been put together so far.
    fn flush(&mut self) -> Result<(), String> {
        if let Some((enc, _)) = self.open.take() {
            self.pending.push(enc.commit());
        }
        self.wait_for(MAX_PENDING)
    }

    /// Queue `ops`, in as many command buffers as they need. `stop` is looked
    /// at between them; false when it was raised and the rest left out.
    fn run(&mut self, ops: &[Op], stop: Option<&AtomicBool>) -> Result<bool, String> {
        for op in ops {
            let kernel = op.which.index();
            let shared = op.which.shared(self.rooms);
            let each = op.which.cost(self.window.1 as u64, &op.args);
            let mut args = op.args;
            (args.batch, args.batches) = self.window;
            let mut left = op.args.count;
            while left > 0 {
                let (mut enc, room) = match self.open.take() {
                    Some(open) => open,
                    None => {
                        if stop.is_some_and(|f| f.load(Ordering::Relaxed)) {
                            return Ok(false);
                        }
                        (self.encoder()?, BUFFER_WORK)
                    }
                };
                let fit = (room / each).clamp(1, u32::MAX as u64) as u32;
                args.count = left.min(fit);
                let threads = args.count as usize * op.which.threads(&args);
                let kernel = self.kernels[kernel].as_ref();
                let kernel = kernel.ok_or("a kernel of the GPU engine is missing")?;
                enc.dispatch(kernel, &args, threads.div_ceil(kernel.group()), &shared);
                args.first += args.count;
                left -= args.count;
                if left == 0 && op.barrier {
                    enc.barrier();
                }
                let room = room.saturating_sub(args.count as u64 * each);
                self.open = Some((enc, room));
                if room == 0 {
                    self.flush()?;
                }
            }
        }
        Ok(true)
    }

    fn encoder(&self) -> Result<Encoder, String> {
        let fixed: Vec<&Buf> = self.fixed.iter().collect();
        let written = [
            &self.regrets,
            &self.sums,
            &self.corrections,
            &self.mass,
            &self.roots,
        ];
        let written: Vec<&Buf> = written.into_iter().chain(&self.work).collect();
        self.device.encoder(&self.tables, &fixed, &written)
    }
}

impl Drop for MetalPreflop {
    /// Metal ends the program when a command buffer that is being filled is let
    /// go, so the last one is sent off, and nothing runs on after its buffers.
    fn drop(&mut self) {
        let _ = self.synchronize();
        gone();
    }
}

/// A seat's value from what each of its hands is worth.
fn value(root: &[f32]) -> f64 {
    let hands = root.iter().enumerate();
    hands.map(|(h, &v)| class_prob(h) as f64 * v as f64).sum()
}

fn copy(to: &mut [f32], from: &[f32]) {
    const PART: usize = 1 << 18;
    to.par_chunks_mut(PART)
        .zip(from.par_chunks(PART))
        .for_each(|(to, from)| to.copy_from_slice(from));
}

// Lengths of buffers that not every game has.

fn learners_of(plan: &Plan) -> usize {
    plan.trust.as_ref().map_or(0, |t| t.reads.len())
}

fn ranks_of(s: &PreflopSolver, plan: &Plan) -> usize {
    if s.cfg.card_removal {
        plan.reach_blocks * 13
    } else {
        0
    }
}

fn fits_of(s: &PreflopSolver, plan: &Plan) -> usize {
    if s.cfg.folded_cards {
        plan.nodes.len()
    } else {
        0
    }
}

/// With payouts or a side game: a row for each reach block, then the rows for
/// splits.
fn rows_of(s: &PreflopSolver, plan: &Plan) -> usize {
    s.icm.as_ref().map_or(0, |_| plan.reach_blocks + plan.ties)
}

/// With blockers as many again, for the deals that go together.
fn matchups_of(s: &PreflopSolver, plan: &Plan) -> usize {
    (1 + s.cfg.card_removal as usize) * rows_of(s, plan) * NUM_CLASSES
}

/// Bytes of GPU buffers for a planned game.
fn bytes_of(s: &PreflopSolver, plan: &Plan) -> u64 {
    let blocks = plan.reach_blocks + plan.value_blocks + plan.corrections;
    // the learners' arenas, their reaches and those of the players they were read as
    let learners = 4 * learners_of(plan);
    let floats = 2 * metal_plan::arenas(s).0.len()
        + learners
        + blocks * NUM_CLASSES
        + plan.reach_blocks
        + ranks_of(s, plan)
        + fits_of(s, plan)
        + matchups_of(s, plan)
        + plan.forced.len()
        + plan.sources.len()
        + plan.kid_slots.len()
        + plan.lists.len()
        + plan.tie_rows.len()
        + plan.prize_items.len()
        + plan.masks.len()
        + plan.winners.len()
        + plan.changes.len()
        + plan.own_rows.len();
    let as_read = plan.trust.as_ref().map_or(&[][..], |t| &t.as_read);
    let tables = size_of_val(&plan.nodes[..])
        + size_of_val(as_read)
        + size_of_val(&plan.items[..])
        + size_of_val(&plan.leaves[..])
        + size_of_val(&plan.terms[..])
        + size_of_val(&plan.prizes[..])
        + size_of_val(&plan.sevens[..]);
    (floats * 4 + tables) as u64 + TABLES
}

fn op(which: Which, span: Span, p: usize, mode: u32) -> Op {
    Op {
        which,
        args: Args {
            first: span.0,
            count: span.1,
            p: p as u32,
            mode,
            ..Args::default()
        },
        barrier: false,
    }
}

/// What follows may read what was written so far.
fn end(ops: &mut [Op]) {
    if let Some(last) = ops.last_mut() {
        last.barrier = true;
    }
}

/// The dispatches of a plan.
struct Schedule<'a> {
    plan: &'a Plan,
    blockers: bool,
    folded_cards: bool,
    /// Whether 7-2 wins one.
    prize: bool,
}

impl Schedule<'_> {
    fn pass(&self, p: usize) -> Pass {
        let (mut price, mut learn, mut down) = (Vec::new(), Vec::new(), Vec::new());
        self.price(p, false, &mut price);
        self.up(p, 0, &mut learn);
        for level in &self.plan.down {
            push(&mut down, op(Which::Down, level[p], p, 0));
            end(&mut down);
        }
        self.weigh(&[self.plan.by_seat[p].blocks], &mut down);
        Pass {
            seat: p,
            price,
            learn,
            down,
        }
    }

    /// Everybody's reaches; `mode` 1 for the average strategies.
    fn all_down(&self, mode: u32) -> Vec<Op> {
        let mut ops = Vec::new();
        for level in &self.plan.down {
            let count = level.iter().map(|s| s.1).sum();
            push(&mut ops, op(Which::Down, (level[0].0, count), 0, mode));
            end(&mut ops);
        }
        let seats = self.plan.by_seat.iter().map(|s| s.blocks);
        let blocks: Vec<Blocks> = seats.chain([self.plan.roots]).collect();
        self.weigh(&blocks, &mut ops);
        ops
    }

    /// What the pots need to know of new reaches.
    fn weigh(&self, blocks: &[Blocks], ops: &mut Vec<Op>) {
        for b in blocks {
            push(ops, op(Which::Masses, b.list, 0, 0));
            if self.blockers {
                push(ops, op(Which::Ranks, b.list, 0, 0));
            }
        }
        end(ops);
        for b in blocks {
            push(ops, op(Which::Matchups, b.fours, 0, 0));
            push(ops, op(Which::Matchups, b.ties, 0, 1));
        }
        end(ops);
    }

    /// The end of a round. With a trust dial the seats that were read have
    /// arenas of the game's own as well, which fade like everybody's.
    fn discount(&self) -> Vec<Op> {
        let trust = self.plan.trust.as_ref();
        let own = op(
            Which::Discount,
            self.plan.actions,
            0,
            trust.is_some() as u32,
        );
        let learners = trust.map(|t| op(Which::Discount, t.actions, 0, 0));
        [own].into_iter().chain(learners).collect()
    }

    /// Everybody's best response and value under the average strategies, from
    /// their reaches.
    fn evaluation(&self, s: &PreflopSolver) -> Vec<Op> {
        let read = self.plan.trust.as_ref().map_or(&[][..], |t| &t.seats);
        let mut ops = Vec::new();
        for p in 0..self.plan.seats {
            let (read, given) = (read.contains(&p), 2 * self.plan.seats + p);
            if read && self.prize {
                // (its leaves are worth something else to the player it was read as)
                self.price(p, true, &mut ops);
                self.value(p, 4, given, &mut ops);
            }
            self.price(p, false, &mut ops);
            let best = if read || s.constrained_br(p) { 3 } else { 2 };
            self.value(p, best, 2 * p, &mut ops);
            if read && !self.prize {
                self.value(p, 4, given, &mut ops);
            }
            self.value(p, 1, 2 * p + 1, &mut ops);
        }
        ops
    }

    /// HERO's value under the average strategies.
    fn readout(&self, hero: usize) -> Vec<Op> {
        let mut ops = self.all_down(1);
        self.price(hero, false, &mut ops);
        self.value(hero, 1, 2 * hero + 1, &mut ops);
        ops
    }

    /// Seat `p`'s value at the root, from priced leaves, to `roots[to]`.
    fn value(&self, p: usize, mode: u32, to: usize, ops: &mut Vec<Op>) {
        self.up(p, mode, ops);
        ops.push(op(Which::Root, (to as u32, 1), p, 0));
        end(ops);
    }

    /// The money that depends on nobody's range, once for the whole solve.
    fn settled(&self) -> Vec<Op> {
        let mut ops = Vec::new();
        for (p, seat) in self.plan.by_seat.iter().enumerate() {
            push(&mut ops, op(Which::Prizes, seat.settled, p, 0));
        }
        end(&mut ops);
        ops
    }

    /// The values of seat `p`'s leaves. A prize for 7-2 goes by its own range as
    /// well: under a trust dial that is the learner's or, for `as_read`, that of
    /// the player it was read as.
    fn price(&self, p: usize, as_read: bool, ops: &mut Vec<Op>) {
        let seat = &self.plan.by_seat[p];
        push(ops, op(Which::Prizes, seat.prizes, p, 0));
        if self.folded_cards {
            push(ops, op(Which::Fits, seat.leaves, p, 0));
            for level in &seat.levels {
                push(ops, op(Which::Fits, level.own, p, 1)); // (for its folds in `up_own`)
            }
        }
        end(ops);
        for rank in seat.groups.chunk_by(|a, b| a.rank == b.rank) {
            for group in rank {
                let (which, mode) = match group.price {
                    Price::HeadsUp(model) => (Which::HeadsUp, model as u32),
                    Price::Product { alone } => (Which::Product, alone as u32),
                    Price::Deck(n) => (Which::Deck(n), 0),
                    Price::Exact => (Which::Exact, 0),
                    Price::Split => (Which::Split, 0),
                };
                let mut op = op(which, group.span, p, mode);
                op.args.add = (group.rank > 0) as u32;
                push(ops, op);
            }
            end(ops);
        }
        push(ops, op(Which::Leaves, seat.leaves, p, 0));
        end(ops);
        if self.prize {
            let trust = self.plan.trust.as_ref();
            let two = trust.is_some_and(|t| t.seats.contains(&p));
            let own = if two { 1 + as_read as u32 } else { 0 };
            push(ops, op(Which::SevenDeuce, seat.leaves, p, own));
            end(ops);
        }
    }

    /// Seat `p`'s values from the leaves to the root (`up_own` for `mode`).
    fn up(&self, p: usize, mode: u32, ops: &mut Vec<Op>) {
        for level in &self.plan.by_seat[p].levels {
            push(ops, op(Which::Sum, level.sum, p, 0));
            push(ops, op(Which::Own, level.own, p, mode));
            end(ops);
        }
    }
}

fn push(ops: &mut Vec<Op>, op: Op) {
    if op.args.count > 0 {
        ops.push(op);
    }
}
