//! Turn jobs of `solve-cli datagen` (see `solver::datagen_turn`): the
//! generator's job loop for a mix of turn spots, and the check of such a job
//! file.

use std::{
    io::{BufRead, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use rayon::prelude::*;
use solver::{
    datagen::{self, ExampleInputs, JobHeader},
    datagen_mix::Book,
    datagen_turn::{self, Deal, TurnGap, TurnInputs, TurnRecord},
    Solver, Spot,
};

use super::{fail, mix_for, use_gpu, vram_cap, EnvOpts, MixProblem, Opts};
use crate::{solve_quiet, WhenFull};

/// A re-solve of a turn spot may differ from the upload by this much on
/// average (a fraction of the pot, hands weighted by the ranges).
const MAX_MEAN_TURN: f64 = 0.01;
/// And this much of a range may be more than [`datagen_turn::FAR_OFF`] apart.
/// There is no limit for a single hand: a rare one is so small a part of a
/// range that two good solves can price it a fifth of the pot apart.
const MAX_FAR_TURN: f64 = 0.10;
/// Closer than this on average, a re-solve clearly went the way the upload's
/// did. Otherwise the spot is solved once more at the pace of the versions
/// before 1.86.1 ([`solver::Algorithm::published`]), see [`gaps_to_uploads`].
const SAME_WAY: f64 = 0.001;
/// The ranges a flop solve leads to may differ from the upload by this much
/// ([`datagen_turn::range_distance`]): half of a deal's ranges by less than
/// the first, every one by less than the second.
const MAX_RANGE_MEDIAN: f64 = 0.03;
const MAX_RANGE_ANY: f64 = 0.25;
/// A check solves a flop again only if its tree is at most this big (GB), so
/// a validator stays quick and fits beside a generator.
const RECHECK_FLOP_GB: f64 = 8.0;
/// Most examples a turn job may hold.
const MOST_EXAMPLES: u32 = 5000;

pub fn job_path_turn(out: &Path, contributor: &str, job: u64) -> PathBuf {
    out.join(contributor).join(format!("jobt-{job}.jsonl"))
}

fn seconds(t0: std::time::Instant) -> f64 {
    (t0.elapsed().as_secs_f64() * 100.0).round() / 100.0
}

/// Solve one turn spot to `target` % of the pot.
fn solve_turn(
    inputs: &TurnInputs,
    target: f64,
    max_iters: u32,
    env: &EnvOpts,
    gpu: bool,
) -> Result<TurnRecord, String> {
    let t0 = std::time::Instant::now();
    let spot = Spot::new(inputs.spot_config())?;
    // a turn spot is small: full-precision numbers cost nothing and round alike everywhere
    let mut solver = Solver::with_storage(Arc::new(spot), solver::Storage::F32);
    solver.algo = env.algo;
    solver.use_isomorphism = env.iso;
    let (iterations, exploit) = solve_quiet(&mut solver, max_iters, target, gpu, WhenFull::UseCpu);
    solver.ensure_symmetric();
    Ok(TurnRecord {
        kind: "example".into(),
        inputs: inputs.clone(),
        values: datagen_turn::turn_values(&solver)?,
        iterations,
        exploit_pct_pot: (exploit * 10_000.0).round() / 10_000.0,
        seconds: seconds(t0),
    })
}

/// `datagen turn-strength < lines.jsonl > FILE`: for each turn spot on stdin
/// (lines of a turn job file; header and done lines are passed over) how both
/// players' hands stand against the other range
/// ([`datagen_turn::turn_strength`]), nothing solved. Written as whole
/// numbers of 16 bits, low byte first, 65,535 for 1: 2 players x 1,326 hands
/// x 8 numbers a spot, in the order of the lines. tools/turnnet reads it.
pub fn turn_strength() {
    let stdin = std::io::stdin();
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    let mut lines = stdin.lock().lines();
    loop {
        // a few hundred spots at a time: every core busy, little held in memory
        let block: Vec<String> = lines
            .by_ref()
            .take(512)
            .collect::<Result<_, _>>()
            .unwrap_or_else(|e| fail(e.to_string()));
        if block.is_empty() {
            break;
        }
        let bytes: Vec<Result<Vec<u8>, String>> = block
            .par_iter()
            .map(|line| {
                let v: serde_json::Value =
                    serde_json::from_str(line).map_err(|e| format!("turn-strength: {e}"))?;
                if v["type"] != "example" {
                    return Ok(Vec::new());
                }
                let inputs: TurnInputs =
                    serde_json::from_value(v).map_err(|e| format!("turn-strength: {e}"))?;
                let board = solver::cards::parse_cards(&inputs.board)?;
                if board.len() != 4 {
                    return Err(format!("turn-strength: board {}", inputs.board));
                }
                let strength = datagen_turn::turn_strength(&board, &inputs.range);
                Ok(strength
                    .iter()
                    .flatten()
                    .flatten()
                    .flat_map(|x| ((x * 65_535.0).round() as u16).to_le_bytes())
                    .collect())
            })
            .collect();
        for b in bytes {
            out.write_all(&b.unwrap_or_else(|e| fail(e)))
                .unwrap_or_else(|e| fail(e.to_string()));
        }
    }
    out.flush().unwrap_or_else(|e| fail(e.to_string()));
}

/// Solve the flop of a `reached` deal and read its spots' ranges off.
fn reach_turns(
    flop: &ExampleInputs,
    rounds: u32,
    spots: Vec<(TurnInputs, Vec<usize>)>,
    env: &EnvOpts,
) -> Result<Vec<TurnInputs>, String> {
    let gpu = use_gpu();
    let spot = Spot::new(flop.spot_config())?;
    let mut solver = Solver::with_storage(Arc::new(spot), env.storage_for(gpu));
    // The pool's check solves this flop again and compares the ranges after as
    // many rounds, and uploads come from many versions. So it keeps the pace of
    // the version that made the first turn spots: a solve that forgets its
    // first rounds sooner plays other ranges when it is stopped halfway.
    solver.algo = env.algo.published();
    solver.use_isomorphism = env.iso;
    // no accuracy to reach: it stops after its rounds
    solve_quiet(&mut solver, rounds, -1.0, gpu, WhenFull::UseCpu);
    solver.ensure_symmetric();
    spots
        .into_iter()
        .map(|(mut spot, actions)| {
            datagen_turn::fill_ranges(&mut spot, &actions, &solver).map(|_| spot)
        })
        .collect()
}

/// Solve turn spots in order. On a processor several at once, which keeps
/// every core busy where a single small tree would not.
fn solve_turns(
    spots: &[TurnInputs],
    target: f64,
    max_iters: u32,
    env: &EnvOpts,
) -> Result<Vec<TurnRecord>, String> {
    if use_gpu() {
        spots
            .iter()
            .map(|s| solve_turn(s, target, max_iters, env, true))
            .collect()
    } else {
        spots
            .par_iter()
            .map(|s| solve_turn(s, target, max_iters, env, false))
            .collect()
    }
}

/// How far uploaded turn spots are from a re-solve. Versions of GTOpen solve
/// at one of two paces and stop at other, equally good answers, which for one
/// spot in several hundred are as far apart as a wrong solve would be. So a spot
/// that does not come out close is solved at the older pace too, and one of
/// the two counts ([`better`]). True beside a gap: the older pace's.
fn gaps_to_uploads(
    uploads: &[&TurnRecord],
    target: f64,
    max_iters: u32,
    env: &EnvOpts,
) -> Result<Vec<(TurnGap, bool)>, String> {
    let solve = |which: &[&TurnRecord], env: &EnvOpts| -> Result<Vec<TurnGap>, String> {
        let spots: Vec<TurnInputs> = which.iter().map(|r| r.inputs.clone()).collect();
        let mine = solve_turns(&spots, target, max_iters, env)?;
        Ok(which
            .iter()
            .zip(&mine)
            .map(|(r, m)| datagen_turn::compare_turn_values(&r.inputs.range, &m.values, &r.values))
            .collect())
    };
    let mut gaps: Vec<_> = solve(uploads, env)?
        .into_iter()
        .map(|gap| (gap, false))
        .collect();
    let apart: Vec<usize> = (0..gaps.len()).filter(|&i| doubtful(&gaps[i].0)).collect();
    let older = EnvOpts {
        algo: env.algo.published(),
        ..*env
    };
    if older.algo != env.algo {
        let again: Vec<&TurnRecord> = apart.iter().map(|&i| uploads[i]).collect();
        for (&i, gap) in apart.iter().zip(solve(&again, &older)?) {
            gaps[i] = better(gaps[i].0, gap);
        }
    }
    Ok(gaps)
}

/// Whether a re-solve is within both limits of the check.
fn agrees(gap: &TurnGap) -> bool {
    gap.mean <= MAX_MEAN_TURN && gap.far <= MAX_FAR_TURN
}

/// Whether a spot is worth a solve at the older pace. The average alone does
/// not tell: it is taken over both ranges, so much of a narrow range can be
/// far off beside a wide one that fits.
fn doubtful(gap: &TurnGap) -> bool {
    gap.mean > SAME_WAY || !agrees(gap)
}

/// Which of two re-solves of a spot counts, and whether it is the older
/// pace's: the one within both limits, else the closer on average. The
/// numbers of the two are never mixed.
fn better(newer: TurnGap, older: TurnGap) -> (TurnGap, bool) {
    let take_older = match (agrees(&newer), agrees(&older)) {
        (true, false) => false,
        (false, true) => true,
        _ => older.mean < newer.mean,
    };
    (if take_older { older } else { newer }, take_older)
}

/// Solve a whole job of the turn mix `mix` into
/// `<out>/<contributor>/jobt-<job>.jsonl` (written to a .part file first,
/// renamed when complete).
pub fn run_job_turn(
    job: u64,
    contributor: &str,
    o: &Opts,
    env: &EnvOpts,
    book: &Book,
    mix: u32,
) -> Result<PathBuf, String> {
    let m = book
        .mixes
        .get(&mix)
        .ok_or_else(|| format!("game mix {mix} is not known"))?;
    let plan = m
        .turn
        .as_ref()
        .ok_or_else(|| format!("game mix {mix} is not a mix of turn spots"))?;
    let wanted = if o.per_job_set {
        o.per_job
    } else {
        datagen_turn::DEFAULT_PER_JOB_TURN
    };
    // whole deals only
    let deals = wanted.min(MOST_EXAMPLES).div_ceil(plan.spots);
    let target = if o.target_set {
        o.target
    } else {
        datagen_turn::TARGET_TURN
    };
    let cap = vram_cap(o);
    let path = job_path_turn(&o.out, contributor, job);
    std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    let part = path.with_extension("jsonl.part");
    let mut f = std::io::BufWriter::new(
        std::fs::File::create(&part).map_err(|e| format!("{}: {e}", part.display()))?,
    );
    let engine = if use_gpu() { "gpu" } else { "cpu" };
    let mut header = JobHeader::new(
        job,
        contributor,
        deals * plan.spots,
        target,
        o.max_iters,
        engine,
        cap,
        Some((mix, m.key())),
    );
    header.format = datagen_turn::FORMAT_TURN.into();
    header.format_version = datagen_turn::FORMAT_TURN_VERSION;
    header.menu = datagen_turn::MENU_TURN.into();
    writeln!(f, "{}", serde_json::to_string(&header).unwrap()).map_err(|e| e.to_string())?;
    let t0 = std::time::Instant::now();
    for d in 0..deals {
        let td = std::time::Instant::now();
        let (what, spots) = match book.turn_deal(mix, job, d, cap)? {
            Deal::Random(spots) => ("random ranges".to_string(), spots),
            Deal::Reached {
                flop,
                rounds,
                spots,
            } => {
                let spots = reach_turns(&flop, rounds, spots, env)?;
                let what = format!(
                    "from {} {} pot {:.2}bb stack {:.1}bb, {rounds} rounds [{:.1}s]",
                    flop.board,
                    flop.pot_type,
                    flop.pot_bb,
                    flop.stack_bb,
                    td.elapsed().as_secs_f64()
                );
                (what, spots)
            }
        };
        let records = solve_turns(&spots, target, o.max_iters, env)?;
        for rec in &records {
            writeln!(f, "{}", serde_json::to_string(rec).unwrap()).map_err(|e| e.to_string())?;
        }
        println!(
            "  job {job} {:4}/{}  {} turn spots {what}  [{:.1}s]",
            (d + 1) * plan.spots,
            deals * plan.spots,
            records.len(),
            td.elapsed().as_secs_f64()
        );
    }
    let done = serde_json::json!({
        "type": "done", "examples": deals * plan.spots,
        "seconds": (t0.elapsed().as_secs_f64() * 10.0).round() / 10.0,
    });
    writeln!(f, "{done}").map_err(|e| e.to_string())?;
    let f = f.into_inner().map_err(|e| e.to_string())?;
    f.sync_all().ok();
    drop(f);
    std::fs::rename(&part, &path).map_err(|e| e.to_string())?;
    Ok(path)
}

/// What is wrong with one deal of an upload: its spots drawn again, and
/// (for a deal from a solved flop) everything but the ranges compared.
fn check_deal(
    book: &Book,
    mix: u32,
    h: &JobHeader,
    d: u32,
    records: &[TurnRecord],
) -> Option<String> {
    let first = d * records.len() as u32;
    let bare = |s: &TurnInputs| TurnInputs {
        range: [Vec::new(), Vec::new()],
        ..s.clone()
    };
    let deal = match book.turn_deal(mix, h.job, d, h.max_vram_gb) {
        Ok(deal) => deal,
        Err(e) => return Some(format!("example {first}: {e}")),
    };
    let wrong = match &deal {
        Deal::Random(spots) => spots
            .iter()
            .zip(records)
            .position(|(want, r)| *want != r.inputs),
        Deal::Reached { spots, .. } => spots
            .iter()
            .zip(records)
            .position(|(want, r)| want.0 != bare(&r.inputs)),
    };
    if let Some(i) = wrong {
        return Some(format!(
            "example {}: inputs differ from job {} as generated",
            first + i as u32,
            h.job
        ));
    }
    records.iter().find_map(|r| {
        let i = r.inputs.index;
        if let Some(msg) = datagen_turn::sanity_turn(r) {
            return Some(format!("example {i}: {msg}"));
        }
        (r.exploit_pct_pot > h.target_pct * 1.5 && r.iterations < h.max_iterations).then(|| {
            format!(
                "example {i}: exploitability {}% above target",
                r.exploit_pct_pot
            )
        })
    })
}

/// Solve the flop of one deal of the upload again and compare the ranges it
/// leads to. Ok(None): the job has no such deal small enough to do that.
fn check_reached(
    book: &Book,
    mix: u32,
    h: &JobHeader,
    spots: usize,
    records: &[TurnRecord],
    cap: f64,
    env: &EnvOpts,
) -> Result<Option<(u32, f64, f64)>, String> {
    let small: Vec<usize> = (0..records.len() / spots)
        .filter(|&d| {
            records[d * spots]
                .inputs
                .flop
                .as_ref()
                .is_some_and(|f| f.tree_bytes as f64 <= cap * 1e9)
        })
        .collect();
    if small.is_empty() {
        return Ok(None);
    }
    let mut rng = datagen::Rng::new(h.job ^ 0x5EED_F10B);
    let d = small[rng.below(small.len() as u64) as usize];
    let Deal::Reached {
        flop,
        rounds,
        spots: drawn,
    } = book.turn_deal(mix, h.job, d as u32, h.max_vram_gb)?
    else {
        return Err("a deal with a flop is drawn without one".into());
    };
    let mine = reach_turns(&flop, rounds, drawn, env)?;
    let mut apart: Vec<f64> = mine
        .iter()
        .zip(&records[d * spots..])
        .flat_map(|(a, b)| {
            [0, 1].map(|p: usize| datagen_turn::range_distance(&a.range[p], &b.inputs.range[p]))
        })
        .collect();
    apart.sort_by(f64::total_cmp);
    Ok(Some((
        (d * spots) as u32,
        apart[apart.len() / 2],
        apart[apart.len() - 1],
    )))
}

/// Check a turn job file: the header and its game mix, every example's
/// inputs drawn again from (mix, job, index, cap), the values for
/// plausibility, a re-solve of a few turn spots, and of one flop to see that
/// it leads to the ranges in the file. Prints the same one-line summary as
/// the check of a flop job (with `"street": "turn"`) and exits 0, 2 (refused)
/// or 3 (cannot tell now).
pub fn verify_turn(file: &str, o: &Opts, env: &EnvOpts) -> ! {
    let mut errors: Vec<String> = Vec::new();
    let reader = std::io::BufReader::new(
        std::fs::File::open(file).unwrap_or_else(|e| fail(format!("{file}: {e}"))),
    );
    let mut header: Option<JobHeader> = None;
    let mut records: Vec<TurnRecord> = Vec::new();
    let mut done_seen = false;
    for (n, line) in reader.lines().enumerate() {
        let parsed = line
            .map_err(|e| e.to_string())
            .and_then(|l| serde_json::from_str::<serde_json::Value>(&l).map_err(|e| e.to_string()));
        let v = match parsed {
            Ok(v) => v,
            Err(e) => {
                errors.push(format!("line {}: bad JSON ({e})", n + 1));
                break;
            }
        };
        match v["type"].as_str() {
            Some("header") if n == 0 => match serde_json::from_value::<JobHeader>(v) {
                Ok(h) => header = Some(h),
                Err(e) => errors.push(format!("bad header: {e}")),
            },
            Some("example") if !done_seen => match serde_json::from_value::<TurnRecord>(v) {
                Ok(r) => {
                    if r.inputs.index != records.len() as u32 {
                        errors.push(format!("line {}: out of order", n + 1));
                    }
                    records.push(r);
                }
                Err(e) => errors.push(format!("line {}: bad example ({e})", n + 1)),
            },
            Some("done") => done_seen = true,
            _ => errors.push(format!("line {}: unexpected record", n + 1)),
        }
        if errors.len() > 20 {
            break;
        }
    }
    let mut resolved = Vec::new();
    // the examples whose re-solve at the older pace counted
    let mut older_pace = Vec::new();
    let mut ranges = serde_json::Value::Null;
    if let Some(h) = &header {
        if h.format_version != datagen_turn::FORMAT_TURN_VERSION
            || h.menu != datagen_turn::MENU_TURN
            || h.generator_version < datagen_turn::TURN_GENERATOR
            || !datagen::ACCEPTED_GENERATORS.contains(&h.generator_version)
        {
            errors.push(format!(
                "header is {} v{} generator v{} menu {}; this build expects v{} generator v{} on, menu {}",
                h.format,
                h.format_version,
                h.generator_version,
                h.menu,
                datagen_turn::FORMAT_TURN_VERSION,
                datagen_turn::TURN_GENERATOR,
                datagen_turn::MENU_TURN
            ));
        }
        let mut found: Option<(Book, u32, usize)> = None;
        match h.mix {
            None => errors.push("the header names no game mix".into()),
            Some(id) if datagen::job_mix(h.job) != id => errors.push(format!(
                "job {} is not a job number of game mix {id}",
                h.job
            )),
            Some(id) => match mix_for(o, id) {
                Ok(sync) => {
                    let mix = &sync.book.mixes[&id];
                    if mix.withdrawn {
                        errors.push(format!(
                            "game mix {id} was withdrawn: its jobs are no longer accepted"
                        ));
                    } else if h.mix_key.as_deref() != Some(mix.key().as_str()) {
                        errors.push(format!("drawn from another version of game mix {id} (key {}, the published mix has {})",
                                            h.mix_key.as_deref().unwrap_or("none"), mix.key()));
                    } else if let Some(plan) = mix.turn.clone() {
                        found = Some((sync.book, id, plan.spots as usize));
                    } else {
                        errors.push(format!("game mix {id} is not a mix of turn spots"));
                    }
                }
                Err(MixProblem::Unknown(msg)) => errors.push(msg),
                Err(MixProblem::Later(msg)) => {
                    eprintln!("cannot check {file} now: {msg}");
                    std::process::exit(3);
                }
            },
        }
        if records.len() as u32 != h.examples {
            errors.push(format!(
                "{} examples, header says {}",
                records.len(),
                h.examples
            ));
        }
        if !(1..=MOST_EXAMPLES).contains(&h.examples) {
            errors.push(format!("a job of {} examples", h.examples));
        }
        if !(h.target_pct > 0.0 && h.target_pct <= 0.5) {
            errors.push(format!(
                "accuracy target {}% pot (above 0, at most 0.5%)",
                h.target_pct
            ));
        }
        if !done_seen {
            errors.push("file is incomplete (no done line)".into());
        }
        if let Some((book, mix, spots)) = found.filter(|_| errors.is_empty()) {
            if !records.len().is_multiple_of(spots) {
                errors.push(format!("{} examples are not whole deals", records.len()));
            } else {
                errors.extend(
                    records
                        .par_chunks(spots)
                        .enumerate()
                        .filter_map(|(d, r)| check_deal(&book, mix, h, d as u32, r))
                        .collect::<Vec<_>>(),
                );
            }
            if errors.is_empty() {
                // a deterministic sample of the turn spots
                let mut rng = datagen::Rng::new(h.job ^ 0x5EED);
                let mut picks: Vec<usize> = Vec::new();
                while picks.len() < o.sample.min(records.len()) {
                    let i = rng.below(records.len() as u64) as usize;
                    if !picks.contains(&i) {
                        picks.push(i);
                    }
                }
                let again: Vec<&TurnRecord> = picks.iter().map(|&i| &records[i]).collect();
                match gaps_to_uploads(&again, h.target_pct, h.max_iterations, env) {
                    Ok(gaps) => {
                        for (&i, (gap, older)) in picks.iter().zip(&gaps) {
                            if *older {
                                older_pace.push(i);
                            }
                            if !agrees(gap) {
                                errors.push(format!(
                                    "example {i}: re-solve differs (mean {:.4} pot, {:.1}% of a range far off)",
                                    gap.mean,
                                    100.0 * gap.far
                                ));
                            }
                            resolved.push(datagen::VerifyResult {
                                index: i as u32,
                                mean_abs_diff: gap.mean,
                                max_abs_diff: gap.max,
                            });
                        }
                    }
                    Err(e) => errors.push(format!("a re-solve failed: {e}")),
                }
                // and one of the flops the reached ranges come from
                let cap = o
                    .max_vram
                    .filter(|c| *c > 0.0)
                    .unwrap_or(RECHECK_FLOP_GB)
                    .min(super::detected_cap_gb());
                if o.sample > 0 {
                    match check_reached(&book, mix, h, spots, &records, cap, env) {
                        Ok(None) => {}
                        Ok(Some((i, half, most))) => {
                            if half > MAX_RANGE_MEDIAN || most > MAX_RANGE_ANY {
                                errors.push(format!("examples {i} on: the flop solve leads to other ranges (half of them {half:.3} apart or more, one {most:.3})"));
                            }
                            ranges = serde_json::json!({"index": i, "median": half, "most": most});
                        }
                        Err(e) => errors.push(format!("a flop could not be solved again: {e}")),
                    }
                }
            }
        }
    } else {
        errors.push("missing header".into());
    }
    let summary = serde_json::json!({
        "file": file,
        "ok": errors.is_empty(),
        "street": "turn",
        "job": header.as_ref().map(|h| h.job),
        "contributor": header.as_ref().map(|h| h.contributor.clone()),
        "mix": header.as_ref().and_then(|h| h.mix),
        "examples": records.len(),
        "errors": errors,
        "resolved": resolved,
        "older_pace": older_pace,
        "ranges": ranges,
    });
    println!("{summary}");
    std::io::stdout().flush().ok();
    std::process::exit(if errors.is_empty() { 0 } else { 2 });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gap(mean: f64, far: f64) -> TurnGap {
        TurnGap {
            mean,
            far,
            max: far,
        }
    }

    #[test]
    fn a_re_solve_within_both_limits_counts_before_a_closer_one() {
        // closer on average, but too much of a range far off
        let (near, fits) = (gap(0.004, 0.12), gap(0.006, 0.09));
        assert_eq!(better(near, fits), (fits, true));
        assert_eq!(better(fits, near), (fits, false));
        // both fit, or neither: the closer one, with its own numbers
        assert_eq!(better(fits, gap(0.001, 0.0)), (gap(0.001, 0.0), true));
        let (a, b) = (gap(0.02, 0.05), gap(0.005, 0.3));
        assert_eq!(better(a, b), (b, true));
        assert!(!agrees(&better(a, b).0), "two half fits do not make one");
    }

    #[test]
    fn a_narrow_range_far_off_is_solved_again() {
        assert!(!doubtful(&gap(0.001, 0.1)));
        assert!(doubtful(&gap(0.002, 0.0)));
        assert!(doubtful(&gap(0.0009, 0.12)), "a small average hides it");
        assert!(doubtful(&gap(f64::NAN, 0.0)) && !agrees(&gap(f64::NAN, 0.0)));
    }
}
