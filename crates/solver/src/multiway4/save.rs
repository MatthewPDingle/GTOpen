//! Local checkpoints. Rebuild the public game from its config, then read
//! the original arenas, including quantization scales and PCFR+ predictions.
//! Bump the magic if the betting or runout block order ever changes.

use super::{solver::valid_strategy, tree::Kind, without_locks::Play, Mw4Solver, Mw4Spot};
use crate::{
    store::Store,
    without_locks::{KeepsPlay, Kept, SavedPlay},
    Algorithm, Storage,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    io::{self, BufReader, BufWriter, Read, Write},
    sync::Arc,
};

// GTOMW numbers denote three-player save versions. Use a separate
// prefix for four-player postflop, then the two-digit format version.
const MAGIC: &[u8; 8] = b"GTO4PF01";
const MAX_HEADER: usize = 16 << 20;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    config: Value,
    entries: u64,
    blocks: u32,
    iteration: u32,
    storage: Storage,
    algo: Algorithm,
    iso: bool,
    prediction: bool,
    locks: BTreeMap<u32, Vec<f32>>,
    /// Where the play without the locks is, if it is in the file. A program
    /// that does not know it refuses one that has it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    without_locks: Option<SavedPlay>,
}

// Even a one-bit change in a stack or bet size can change the tree rebuilt on
// load, and serde_json did not always read a number back exactly
// (`float_roundtrip`, since 1.127.0). These files keep their format: swap every
// config float with its tagged IEEE bits in both directions. Integers
// (e.g. field counts), ranges and board strings are left alone.
fn swap_floats(v: &mut Value) {
    match v {
        Value::Number(n) if n.is_f64() => {
            *v = serde_json::json!({ "$f64": n.as_f64().unwrap().to_bits() });
        }
        Value::Object(m) if m.len() == 1 && m.contains_key("$f64") => {
            if let Some(bits) = m["$f64"].as_u64() {
                *v = f64::from_bits(bits).into();
            }
        }
        Value::Object(m) => m.values_mut().for_each(swap_floats),
        Value::Array(a) => a.iter_mut().for_each(swap_floats),
        _ => {}
    }
}

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

fn write<T: Copy, const N: usize>(
    w: &mut impl Write,
    xs: &[T],
    le: fn(T) -> [u8; N],
) -> io::Result<()> {
    for &x in xs {
        w.write_all(&le(x))?;
    }
    Ok(())
}

fn read<T, const N: usize>(
    r: &mut impl Read,
    xs: &mut [T],
    le: fn([u8; N]) -> T,
) -> io::Result<()> {
    let mut bytes = [0; N];
    for x in xs {
        r.read_exact(&mut bytes)?;
        *x = le(bytes);
    }
    Ok(())
}

fn write_store(w: &mut impl Write, store: &Store) -> io::Result<()> {
    let floats = match store {
        Store::F32(v) => v,
        Store::I16 { q, scale } => {
            write(w, q.as_slice(), i16::to_le_bytes)?;
            scale
        }
        Store::U16 { q, scale } => {
            write(w, q.as_slice(), u16::to_le_bytes)?;
            scale
        }
    };
    write(w, floats.as_slice(), f32::to_le_bytes)
}

/// Fill `store`. Numbers that are not `signed` cannot be negative.
fn read_store(r: &mut impl Read, store: &mut Store, signed: bool) -> io::Result<()> {
    let (floats, signed) = match store {
        Store::F32(v) => (v, signed),
        Store::I16 { q, scale } => {
            read(r, q.as_mut_slice(), i16::from_le_bytes)?;
            (scale, false)
        }
        Store::U16 { q, scale } => {
            read(r, q.as_mut_slice(), u16::from_le_bytes)?;
            (scale, false)
        }
    };
    read(r, floats.as_mut_slice(), f32::from_le_bytes)?;
    let mut all = floats.as_slice().iter();
    match all.any(|&v| !v.is_finite() || (!signed && v < 0.0)) {
        true => Err(invalid("invalid arena value")),
        false => Ok(()),
    }
}

impl Mw4Solver {
    /// Write one self-contained checkpoint. No re-encoding of compressed blocks.
    pub fn save(&mut self, writer: impl Write) -> io::Result<()> {
        self.ensure_symmetric();
        let without_locks = SavedPlay::of(self);
        let mut config = serde_json::to_value(&self.spot.config)?;
        swap_floats(&mut config);
        let header = serde_json::to_vec(&Header {
            config,
            entries: self.spot.tree.entries,
            blocks: self.spot.tree.blocks,
            iteration: self.iteration,
            storage: self.storage,
            algo: self.algo,
            iso: self.uses_isomorphism(),
            prediction: self.pred.is_some(),
            locks: self.locks.iter().map(|(&id, s)| (id, s.clone())).collect(),
            without_locks,
        })?;
        if header.len() > MAX_HEADER {
            return Err(invalid("four-player checkpoint header too large"));
        }
        let mut w = BufWriter::new(writer);
        w.write_all(MAGIC)?;
        w.write_all(&(header.len() as u32).to_le_bytes())?;
        w.write_all(&header)?;
        let kept = (self.unlocked.iter())
            .filter(|_| without_locks.is_some_and(SavedPlay::is_kept))
            .map(|kept| &kept.play.strat);
        for store in [&self.regrets, &self.strat]
            .into_iter()
            .chain(self.pred.iter())
            .chain(kept)
        {
            write_store(&mut w, store)?;
        }
        w.flush()
    }

    /// Read one local checkpoint. The two budgets bound expanded tree nodes
    /// and arena bytes (including predictions), respectively.
    pub fn load(reader: impl Read, max_nodes: usize, max_arena_bytes: u64) -> io::Result<Self> {
        let mut r = BufReader::new(reader);
        let mut magic = [0; 8];
        r.read_exact(&mut magic)?;
        let mut len = [0; 4];
        r.read_exact(&mut len)?;
        let len = u32::from_le_bytes(len) as usize;
        if &magic != MAGIC || len > MAX_HEADER {
            return Err(invalid("invalid four-player checkpoint header"));
        }
        let mut header = vec![0; len];
        r.read_exact(&mut header)?;
        let mut h: Header = serde_json::from_slice(&header)?;
        swap_floats(&mut h.config);
        let config = serde_json::from_value(h.config)?;
        let spot = Arc::new(Mw4Spot::new_with_limit(config, Some(max_nodes)).map_err(invalid)?);
        let bytes = spot.arena_bytes(h.storage);
        if h.blocks != spot.tree.blocks
            || h.entries != spot.tree.entries
            || bytes
                .checked_add(if h.prediction { bytes / 2 } else { 0 })
                .is_none_or(|total| total > max_arena_bytes)
            || (h.iso && !h.locks.is_empty())
        {
            return Err(invalid(
                "inconsistent or over-budget four-player checkpoint",
            ));
        }
        // Block numbers increase with decision order. Terminal and chance
        // nodes do not allocate blocks, so look up the last decision <= id.
        let decisions: Vec<_> = spot
            .tree
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, Kind::Action(_)))
            .collect();
        for (&id, sigma) in &h.locks {
            if id >= h.blocks {
                return Err(invalid("unknown lock block"));
            }
            let n = decisions[decisions.partition_point(|n| n.block <= id) - 1];
            let Kind::Action(p) = n.kind else {
                unreachable!()
            };
            let nh = spot.hands[p].len();
            if sigma.len() != n.actions.len() * nh || !valid_strategy(sigma, nh) {
                return Err(invalid("invalid lock frequencies"));
            }
        }
        let mut s = Self::new(spot, h.storage);
        s.set_use_isomorphism(h.iso).map_err(invalid)?;
        s.iteration = h.iteration;
        s.algo = h.algo;
        s.locks = h.locks.into_iter().collect();
        s.solved_with_locks =
            !s.locks.is_empty() && h.without_locks != Some(SavedPlay::Averages);
        s.pred = h.prediction.then(|| s.regrets.duplicate());
        for (i, store) in [&mut s.regrets, &mut s.strat]
            .into_iter()
            .chain(s.pred.iter_mut())
            .enumerate()
        {
            read_store(&mut r, store, i != 1)?;
        }
        if let Some(SavedPlay::Kept { pct }) = h.without_locks {
            let size = s.play_bytes();
            if s.arena_bytes().saturating_add(size) <= max_arena_bytes {
                let mut play = Store::u16(s.spot.tree.entries, s.spot.tree.blocks as usize);
                read_store(&mut r, &mut play, false)?;
                let play = Play::of(play);
                s.unlocked = Some(Box::new(Kept { play, pct }));
            } else {
                // no room for it beside the solve
                io::copy(&mut r.by_ref().take(size), &mut io::sink())?;
            }
        }
        if r.read(&mut [0])? != 0 {
            return Err(invalid("trailing checkpoint data"));
        }
        s.validate_checkpoint().map_err(invalid)?;
        Ok(s)
    }
}
