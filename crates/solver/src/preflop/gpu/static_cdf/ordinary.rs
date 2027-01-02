//! Static rank-boundary CDFs for ordinary GPU batches (C24).
use super::*;

pub(crate) fn kernel_source() -> Result<String, String> {
    let original = super::integrated_source()?;
    let mut output = original.clone();
    for (old_name, new_name) in [
        ("pf_static_cdf", "pf_ordinary_static_cdf"),
        ("pf_static_terminal", "pf_ordinary_static_terminal"),
    ] {
        let start = original
            .find(&format!("extern \"C\" __global__ void {old_name}("))
            .ok_or("C24 source start")?;
        let end = start + original[start..].find("\n}\n").ok_or("C24 source end")? + 3;
        let mut function = original[start..end].replace(old_name, new_name);
        let alias = if old_name == "pf_static_cdf" {
            "    if (aliases[blockIdx.x] != blockIdx.x) return;\n"
        } else {
            "                cdf_slot = aliases[cdf_slot];\n"
        };
        if function.matches(alias).count() != 1
            || function.matches("const u32* aliases, ").count() != 1
        {
            return Err("C24 alias removal invariant".into());
        }
        function = function
            .replace(alias, "")
            .replace("const u32* aliases, ", "");
        if function.contains("aliases") {
            return Err("C24 must not depend on duplicate aliases".into());
        }
        output += &function;
    }
    Ok(output)
}

// Keep the ordinary packed reader and the Gauss tables verbatim. NVRTC
// would otherwise compile the whole solver a second time for side pots,
// including the standalone test kernels and the shared-table variants.
pub(crate) fn side_pot_source() -> Result<String, String> {
    let src = kernel_source()?;
    let between = |start: &str, end: &str| -> Result<&str, String> {
        let begin = src.find(start).ok_or("missing packed CDF definition")?;
        let part = &src[begin..];
        Ok(&part[..part.find(end).ok_or("missing packed CDF delimiter")?])
    };
    let mut out = format!("typedef unsigned int u32;\n#define NC {NUM_CLASSES}\n");
    out += between("__constant__ float PF_MW_T[5]", "template<int Q, int O>")?;
    out += between(
        "template<int Q, int O>\n__device__ __forceinline__ float pf_static_init(",
        "\n}\n",
    )?;
    out += "\n}\n";
    out += between(
        "extern \"C\" __global__ void pf_ordinary_static_terminal(",
        "\n}\n",
    )?;
    out += "\n}\n";
    out += include_str!("writer.cu");
    out += include_str!("side_pots.cu");
    Ok(out)
}

// Sample windows start on whole batch boundaries. The writer can look
// up the class and its destination within a batch with a single load.
fn encode_writer(maps: &mut Maps, deck: &CoupledDeck, batch: usize) {
    let rows = maps.prefix.as_chunks_mut::<{ NUM_CLASSES + 1 }>().0;
    for (sample, prefix) in rows.iter_mut().enumerate() {
        let base = maps.offsets[sample] - maps.offsets[sample - sample % batch];
        prefix[0] = base;
        for (i, dst) in prefix[1..].iter_mut().enumerate() {
            let at = if *dst == u32::MAX { 0 } else { base + *dst };
            debug_assert!(at < maps.stride);
            *dst = (at << 8) | deck.order[sample * NUM_CLASSES + i];
        }
    }
}

/// The same encoded rows for a solve in parts. Its CDF allocation is
/// already packed, so it never needs the ordinary engine's promotion.
pub(in super::super) fn side_pot_tables(
    deck: &CoupledDeck,
    batch: usize,
) -> (Vec<u32>, Vec<u32>, Vec<u32>, u32) {
    let mut maps = Maps::with_batch(deck, batch);
    encode_writer(&mut maps, deck, batch);
    (maps.prefix, maps.hand, maps.offsets, maps.stride)
}

#[test]
fn encoded_writer_covers_each_rank_boundary_in_every_batch() {
    let deck = CoupledDeck::shared();
    for batch in [1, 2, 4, 8, 16, 32] {
        let mut maps = Maps::with_batch(&deck, batch);
        encode_writer(&mut maps, &deck, batch);
        let rows = maps.prefix.as_chunks::<{ NUM_CLASSES + 1 }>().0;
        for (sample, prefix) in rows.iter().enumerate() {
            let base = maps.offsets[sample] - maps.offsets[sample - sample % batch];
            assert_eq!(prefix[0], base);
            let mut last = base;
            for (i, &word) in prefix[1..].iter().enumerate() {
                let h = deck.order[sample * NUM_CLASSES + i];
                assert_eq!(word & 255, h);
                let class = sample * NUM_CLASSES + h as usize;
                assert_eq!(maps.hand[class] + base, last);
                if deck.upper[class] == i as u32 + 1 {
                    last += 1;
                    assert_eq!(word >> 8, last);
                } else {
                    assert_eq!(word >> 8, 0);
                }
            }
            assert!(last < maps.stride);
            assert_eq!(
                last - base + 1,
                maps.offsets[sample + 1] - maps.offsets[sample]
            );
        }
    }
}

#[cfg(test)]
pub(crate) fn set_failure_stage(stage: u32) {
    FAIL_STAGE.set(stage);
}
#[cfg(test)]
thread_local! {static FAIL_STAGE:std::cell::Cell<u32>=const{std::cell::Cell::new(0)};}
#[cfg(test)]
pub(in super::super) fn fault(stream: &Arc<CudaStream>, stage: u32) -> Result<(), String> {
    if FAIL_STAGE.get() != stage {
        return Ok(());
    }
    FAIL_STAGE.set(0);
    let err = stream.alloc_zeros::<u8>(1usize << 50).unwrap_err();
    #[cfg(not(feature = "rocm"))]
    assert_eq!(err.0, sys::CUresult::CUDA_ERROR_OUT_OF_MEMORY);
    Err(format!("C24 allocation stage {stage}: {}", e(err)))
}

pub(crate) fn compatible(g: &PreflopGpu) -> bool {
    #[cfg(feature = "preflop-research")]
    if g.research_unit_probability || g.research_samples != SAMPLES as u32 {
        return false;
    }
    !g.warmed
        && !g.eval_warmed
        && g.static_cdf.is_none()
        && g.research_exact_reuse.is_none()
        && g.research_cohorts.is_none()
        && g.rnr.is_none()
        && g.compact_cdf_compatible()
        && (1..=32).contains(&g.mw_batch)
}

/// `kernel_source` compiled for this card, once per process.
pub(crate) fn compiled(
    ctx: &Arc<CudaContext>,
    sides: bool,
) -> Result<crate::device::nvrtc::Ptx, String> {
    static PTX: [std::sync::OnceLock<Result<crate::device::nvrtc::Ptx, String>>; 2] =
        [const { std::sync::OnceLock::new() }; 2];
    PTX[sides as usize]
        .get_or_init(|| {
            crate::gpu::ensure_cuda()?;
            let (major, minor) = ctx.compute_capability().map_err(e)?;
            let arch: &'static str = Box::leak(format!("compute_{major}{minor}").into_boxed_str());
            crate::device::nvrtc::compile_ptx_with_opts(
                if sides {
                    side_pot_source()?
                } else {
                    kernel_source()?
                },
                crate::device::nvrtc::CompileOptions {
                    arch: Some(arch),
                    ..Default::default()
                },
            )
            .map_err(e)
        })
        .clone()
}

pub(crate) fn promote(
    mut g: PreflopGpu,
    s: &PreflopSolver,
    budget: u64,
) -> Result<PreflopGpu, String> {
    if !compatible(&g) {
        return Err("C24 requires a fresh ordinary compact normalized full-sample engine".into());
    }
    let capacity = g.d_mw_normalized.len() / NUM_CLASSES;
    let expected = capacity
        .checked_mul(g.mw_batch as usize)
        .and_then(|x| x.checked_mul(170))
        .ok_or("C24 original capacity overflow")?;
    if g.d_mw_cdf.len() != expected && !(g.sp_ncoupled > 0 && g.d_mw_cdf.is_empty()) {
        return Err("C24 CDF allocation must match its unchanged batch".into());
    }
    let sides = g.sp_ncoupled > 0;
    let deck = s.multiway.as_ref().ok_or("C24 fixed ranks missing")?;
    let mut maps = Maps::with_batch(deck, g.mw_batch as usize);
    if sides {
        encode_writer(&mut maps, deck, g.mw_batch as usize);
    }
    let elements = capacity
        .checked_mul(maps.stride as usize)
        .ok_or("C24 packed capacity overflow")?;
    narrow_offsets::check_elements(elements)?;
    let original_bytes = expected * 4;
    let metadata = (maps.prefix.len() + maps.hand.len() + maps.offsets.len()) * 4;
    let before: usize = ordinary_buffer_bytes(&g).values().sum();
    let final_bytes = before
        .checked_sub(g.d_mw_cdf.len() * 4)
        .and_then(|x| x.checked_add(elements * 4))
        .and_then(|x| x.checked_add(metadata))
        .ok_or("C24 budget overflow")?;
    let reserve = 256 * 1024 * 1024;
    // (not among the buffers counted above)
    let exact = g.three_way.as_ref().map_or(0, |t| t.bytes());
    if (final_bytes + exact) as u128 + reserve as u128 > budget as u128 * 1_000_000 {
        return Err("C24 final allocation exceeds reserved budget".into());
    }
    let (free, _) = crate::device::memory(&g._ctx)
        .ok_or_else(|| "the graphics card's memory could not be read".to_string())?;
    let extra = (elements * 4).saturating_sub(g.d_mw_cdf.len() * 4);
    if (metadata + extra + reserve) as u64 > free {
        return Err("C24 metadata construction lacks free-memory reserve".into());
    }
    let prefix = g.stream.clone_htod(&maps.prefix).map_err(e)?;
    let hand = g.stream.clone_htod(&maps.hand).map_err(e)?;
    let offsets = g.stream.clone_htod(&maps.offsets).map_err(e)?;
    #[cfg(test)]
    fault(&g.stream, 1)?;
    g.stream.synchronize().map_err(e)?;
    let empty = g.stream.null::<f32>().map_err(e)?;
    drop(std::mem::replace(&mut g.d_mw_cdf, empty));
    g.stream.synchronize().map_err(e)?;
    #[cfg(test)]
    fault(&g.stream, 2)?;
    g.d_mw_cdf = g.stream.alloc_zeros::<f32>(elements).map_err(e)?;
    #[cfg(test)]
    fault(&g.stream, 3)?;
    let ptx = compiled(&g._ctx, sides)?;
    let module = g._ctx.load_module(ptx.clone()).map_err(e)?;
    let writer = module
        .load_function(if sides {
            "pf_side_pot_cdf"
        } else {
            "pf_ordinary_static_cdf"
        })
        .map_err(e)?;
    let side_pots = sides
        .then(|| {
            module
                .load_function("pf_ordinary_static_side_pots")
                .map_err(e)
        })
        .transpose()?;
    let terminal = module
        .load_function("pf_ordinary_static_terminal")
        .map_err(e)?;
    #[cfg(all(test, feature = "preflop-research"))]
    if let Ok(folder) = std::env::var("PREFLOP_GPU_ORDINARY_STATIC_OUTPUT") {
        let folder = std::path::PathBuf::from(folder);
        std::fs::create_dir_all(&folder).map_err(e)?;
        let file = folder.join("candidate.ptx");
        if file.exists() {
            assert_eq!(std::fs::read_to_string(file).unwrap(), ptx.to_src());
        } else {
            std::fs::write(file, ptx.to_src()).map_err(e)?;
            std::fs::write(
                folder.join("candidate.cu"),
                if sides {
                    side_pot_source()?
                } else {
                    kernel_source()?
                },
            )
            .map_err(e)?;
            let mut resources = Vec::new();
            for (name, f) in [("writer", &writer), ("terminal", &terminal)] {
                resources.push(json!({"kernel":name,"registers":f.num_regs().map_err(e)?,"shared_bytes":f.shared_size_bytes().map_err(e)?,"local_bytes":f.local_size_bytes().map_err(e)?}));
            }
            std::fs::write(
                folder.join("resources.json"),
                serde_json::to_vec_pretty(&resources).map_err(e)?,
            )
            .map_err(e)?;
        }
    }
    g.static_cdf = Some(Packed {
        prefix,
        hand,
        offsets,
        writer,
        terminal,
        side_pots,
        stride: maps.stride,
        original_bytes,
    });
    assert_eq!(
        ordinary_buffer_bytes(&g).values().sum::<usize>() + g.static_cdf.as_ref().unwrap().bytes(),
        final_bytes
    );
    Ok(g)
}

pub(crate) fn launch(
    g: &mut PreflopGpu,
    p: i32,
    gate: i32,
    start: u32,
    count: u32,
    sample_start: u32,
    sample_count: u32,
    samples: u32,
) -> Result<(), String> {
    unsafe {
        #[cfg(test)]
        g.phase_mark("cdf", p)?;
        let k = g.static_cdf.as_ref().ok_or("C24 tables missing")?;
        g.stream
            .launch_builder(&k.writer)
            .arg(&g.d_mw_work)
            .arg(&start)
            .arg(&g.d_mw_blocks)
            .arg(&g.d_mw_order)
            .arg(&g.d_mw_normalized)
            .arg(&g.d_reach_mass)
            .arg(&g.d_mw_active)
            .arg(&gate)
            .arg(&g.use_mw_compact)
            .arg(&mut g.d_mw_cdf)
            .arg(&sample_start)
            .arg(&sample_count)
            .arg(&g.mw_batch)
            .arg(&k.stride)
            .arg(&k.prefix)
            .arg(&k.offsets)
            .launch(LaunchConfig {
                // One block per slot takes the whole batch, so a slot that
                // needs no table costs one block instead of one per four samples.
                grid_dim: (count, 1, 1),
                block_dim: (128, 1, 1),
                shared_mem_bytes: 0,
            })
            .map_err(e)?;
        #[cfg(test)]
        g.phase_mark("coupled_terminals", p)?;
        let k = g.static_cdf.as_ref().ok_or("C24 tables missing")?;
        if let Some(side_pots) = &k.side_pots {
            let exact = g.three_way.is_some() as i32;
            g.stream
                .launch_builder(side_pots)
                .arg(&g.d_sp_terms)
                .arg(&p)
                .arg(&g.np)
                .arg(&g.d_sp_start)
                .arg(&g.d_sp_amount)
                .arg(&g.d_sp_mask)
                .arg(&g.d_reach_src)
                .arg(&g.d_sp_prob)
                .arg(&g.d_mw_slots)
                .arg(&g.d_mw_compact)
                .arg(&g.mw_union_slots)
                .arg(&g.d_mw_cdf)
                .arg(&k.hand)
                .arg(&k.stride)
                .arg(&k.offsets)
                .arg(&sample_start)
                .arg(&sample_count)
                .arg(&samples)
                .arg(&exact)
                .arg(&g.d_val_slot)
                .arg(&mut g.d_val)
                .launch(LaunchConfig {
                    block_dim: (192, 1, 1),
                    ..PreflopGpu::cfg(g.sp_ncoupled)
                })
                .map_err(e)?;
        }
        if g.mw_nterms == 0 {
            return Ok(());
        }
        g.stream
            .launch_builder(&k.terminal)
            .arg(&g.d_mw_terms)
            .arg(&p)
            .arg(&g.np)
            .arg(&g.d_live)
            .arg(&g.d_pots)
            .arg(&g.d_inv)
            .arg(&g.d_reach_src)
            .arg(&g.d_mw_prob)
            .arg(&g.d_mw_slots)
            .arg(&g.d_mw_compact)
            .arg(&g.mw_union_slots)
            .arg(&g.use_mw_compact)
            .arg(&g.d_mw_cdf)
            .arg(&k.hand)
            .arg(&g.d_mw_upper)
            .arg(&sample_start)
            .arg(&sample_count)
            .arg(&g.mw_batch)
            .arg(&samples)
            .arg(&g.d_val_slot)
            .arg(&mut g.d_val)
            .arg(&k.stride)
            .arg(&k.offsets)
            .arg(&0i32)
            .launch(LaunchConfig {
                block_dim: (192, 1, 1),
                ..PreflopGpu::cfg(g.mw_nterms)
            })
            .map_err(e)?;
    }
    Ok(())
}

#[cfg(all(test, feature = "preflop-research"))]
mod tests;

pub(crate) fn ordinary_buffer_bytes(
    g: &PreflopGpu,
) -> std::collections::BTreeMap<&'static str, usize> {
    let mut result = std::collections::BTreeMap::new();
    macro_rules! add { ($($field:ident),*) => { $(result.insert(stringify!($field),g.$field.len()*4);)* }; }
    add!(
        d_kind,
        d_actor,
        d_na,
        d_off,
        d_cstart,
        d_children,
        d_live,
        d_winner,
        d_potf,
        d_pots,
        d_inv,
        d_rw,
        d_potg,
        d_calib,
        d_cbase,
        d_eq,
        d_eq_slots,
        d_eq_blocks,
        d_eq_work,
        d_eq_cache,
        d_mw_order,
        d_mw_lower,
        d_mw_upper,
        d_mw_slots,
        d_mw_blocks,
        d_mw_work,
        d_mw_cdf,
        d_mw_normalized,
        d_mw_compact,
        d_mw_terms,
        d_mw_active,
        d_mw_prob,
        d_cprob,
        d_act_nodes,
        d_terms,
        d_src,
        d_foff,
        d_forced,
        d_regrets,
        d_strat,
        d_reach_src,
        d_reach,
        d_reach_mass,
        d_val_slot,
        d_val,
        d_eval_roots
    );
    result
}
