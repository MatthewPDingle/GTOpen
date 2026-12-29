//! Exact within-traverser CDF reuse. Isolated throughput prototype.
use super::*;
pub(super) struct ExactReuse {
    pub(super) classify: CudaFunction,
    pub(super) cdf: CudaFunction,
    pub(super) terminal: CudaFunction,
    pub(super) table: CudaSlice<u32>,
    pub(super) aliases: CudaSlice<u32>,
}
/// A CUDA source with LF line endings. Git for Windows checks text files out
/// with CRLF by default (`core.autocrlf`), `include_str!` keeps that, and the
/// rewrites here and in `static_cdf` match several lines at once.
pub(super) fn lf(source: &str) -> String {
    source.replace("\r\n", "\n")
}
pub(super) fn kernel_source(unrolled: bool) -> Result<String, String> {
    rewritten(
        include_str!("../kernels.cu"),
        include_str!("exact_reuse.cu"),
        unrolled,
    )
}
/// `kernel_source` from the two files' text, whatever its line endings.
pub(super) fn rewritten(kernels: &str, reuse: &str, unrolled: bool) -> Result<String, String> {
    let base = &*lf(kernels);
    let original_cdf = base
        .split("extern \"C\" __global__ void pf_multiway_cdf(")
        .nth(1)
        .ok_or("CDF source")?
        .split("// Memory-constrained fallback.")
        .next()
        .ok_or("CDF end")?;
    let cdf=format!("extern \"C\" __global__ void pf_exact_reuse_cdf({original_cdf}")
        .replace("u32 batch_capacity)","u32 batch_capacity, const u32* aliases)")
        .replace("    u32 slot = work[start + blockIdx.x];","    if (aliases[blockIdx.x] != blockIdx.x) return;\n    u32 slot = work[start + blockIdx.x];");
    let original_terminal = base
        .split("extern \"C\" __global__ void pf_multiway_terminal(")
        .nth(1)
        .ok_or("terminal source")?
        .split("// Minimum-memory compatibility entry:")
        .next()
        .ok_or("terminal end")?;
    let terminal=format!("extern \"C\" __global__ void pf_exact_reuse_terminal({original_terminal}")
        .replace("float* val)","float* val, const u32* aliases)")
        .replace("                // Cast before multiplying:","                cdf_slot = aliases[cdf_slot];\n                // Cast before multiplying:");
    if !cdf.contains("const u32* aliases)") || !terminal.contains("cdf_slot = aliases[cdf_slot]") {
        return Err("source rewrite invariant".into());
    }
    let base = super::terminal_unroll::source(base, unrolled)?;
    Ok([base.as_str(), &cdf, &terminal, &lf(reuse)].join("\n"))
}
impl PreflopGpu {
    pub(super) fn exact_reuse_compatible(&self) -> bool {
        self.sp_nterms == 0 && self.compact_cdf_compatible()
    }

    // The ordinary packed kernels can also price side pots. The kernels
    // that share identical reaches across slots or seats still cannot.
    pub(super) fn compact_cdf_compatible(&self) -> bool {
        #[cfg(feature = "preflop-research")]
        if self.research.is_some()
            || self.research_cv.is_some()
            || self.research_behavioral.is_some()
            || self.research_predictive.is_some()
            || self.research_rm_plus.is_some()
            || self.research_pair_control.is_some()
            || self.research_exploration.is_some()
            || self.research_history_units.is_some()
            || self.research_average_opponents.is_some()
            || self.research_normalized_regret.is_some()
            || self.research_learning_mask
            || self.research_root_ranges.is_some()
        {
            return false;
        }
        self.use_multiway != 0
            && self.use_mw_normalized
            && self.use_mw_prepared
            && self.use_mw_compact != 0
            && self.use_tw == 0
    }
    #[cfg(feature = "preflop-research")]
    pub fn enable_research_exact_cdf_reuse(&mut self) -> Result<(), String> {
        self.enable_research_exact_cdf_reuse_mode(false)
    }
    #[cfg(feature = "preflop-research")]
    pub(super) fn enable_research_exact_cdf_reuse_mode(
        &mut self,
        unrolled: bool,
    ) -> Result<(), String> {
        self.enable_research_exact_cdf_reuse_variant(unrolled, false)
    }
    pub(super) fn enable_research_exact_cdf_reuse_variant(
        &mut self,
        unrolled: bool,
        narrow: bool,
    ) -> Result<(), String> {
        if self.warmed
            || self.eval_warmed
            || self.research_exact_reuse.is_some()
            || !self.exact_reuse_compatible()
        {
            return Err("exact CDF reuse requires fresh native compact/normalized engine".into());
        }
        let capacity = self.d_mw_normalized.len() / NUM_CLASSES;
        let table_len = capacity
            .checked_mul(2)
            .and_then(|v| v.checked_next_power_of_two())
            .ok_or("reuse capacity overflow")?;
        if capacity == 0 || (capacity + table_len) * 4 > 16 * 1024 * 1024 {
            return Err("reuse scratch exceeds 16 MiB research cap".into());
        }
        if narrow {
            super::narrow_offsets::check_elements(self.d_mw_cdf.len())?;
        }
        let source = kernel_source(unrolled)?;
        let source = if narrow {
            super::narrow_offsets::source(&source, true)?
        } else {
            source
        };
        let (major, minor) = self._ctx.compute_capability().map_err(e)?;
        let arch: &'static str = Box::leak(format!("compute_{major}{minor}").into_boxed_str());
        static PTX: [std::sync::OnceLock<Result<crate::device::nvrtc::Ptx, String>>; 4] = [
            std::sync::OnceLock::new(),
            std::sync::OnceLock::new(),
            std::sync::OnceLock::new(),
            std::sync::OnceLock::new(),
        ];
        let ptx = PTX[2 * unrolled as usize + narrow as usize]
            .get_or_init(|| {
                crate::device::nvrtc::compile_ptx_with_opts(
                    source,
                    crate::device::nvrtc::CompileOptions {
                        arch: Some(arch),
                        ..Default::default()
                    },
                )
                .map_err(e)
            })
            .clone()?;
        let module = self._ctx.load_module(ptx).map_err(e)?;
        let r = ExactReuse {
            classify: module.load_function("pf_exact_reuse_classify").map_err(e)?,
            cdf: module.load_function("pf_exact_reuse_cdf").map_err(e)?,
            terminal: module.load_function("pf_exact_reuse_terminal").map_err(e)?,
            table: self.stream.alloc_zeros::<u32>(table_len).map_err(e)?,
            aliases: self.stream.alloc_zeros::<u32>(capacity).map_err(e)?,
        };
        self.research_exact_reuse = Some(r);
        Ok(())
    }
    pub(super) fn exact_reuse_terminals(&mut self, p: i32, gate: i32) -> Result<(), String> {
        if !self.exact_reuse_compatible() {
            return Err("incompatible research state after exact reuse enable".into());
        }
        let (start, count) = self.mw_spans[p as usize];
        if count == 0 {
            return Ok(());
        }
        let active_count = self.d_mw_active.len() as u32;
        let r = self.research_exact_reuse.as_mut().ok_or("reuse disabled")?;
        let table_count = r.table.len() as u32;
        let mask = table_count - 1;
        unsafe {
            #[cfg(all(test, feature = "preflop-research"))]
            super::PhaseEventTrace::mark(&mut self.phase_trace, &self.stream, "prepare", p)?;
            if gate != 0 {
                self.stream
                    .launch_builder(&self.f_multiway_clear_active)
                    .arg(&mut self.d_mw_active)
                    .arg(&active_count)
                    .launch(LaunchConfig {
                        grid_dim: (active_count.div_ceil(256), 1, 1),
                        block_dim: (256, 1, 1),
                        shared_mem_bytes: 0,
                    })
                    .map_err(e)?;
            }
            self.stream
                .launch_builder(&self.f_multiway_prepare)
                .arg(&self.d_mw_terms)
                .arg(&self.mw_nterms)
                .arg(&p)
                .arg(&self.np)
                .arg(&self.d_live)
                .arg(&self.d_reach_src)
                .arg(&self.d_reach_mass)
                .arg(&self.d_mw_slots)
                .arg(&mut self.d_mw_active)
                .arg(&mut self.d_mw_prob)
                .arg(&gate)
                .launch(LaunchConfig {
                    grid_dim: (self.mw_nterms.div_ceil(256), 1, 1),
                    block_dim: (256, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
            #[cfg(all(test, feature = "preflop-research"))]
            super::PhaseEventTrace::mark(&mut self.phase_trace, &self.stream, "normalize", p)?;
            self.stream
                .launch_builder(&self.f_multiway_normalize)
                .arg(&self.d_mw_work)
                .arg(&start)
                .arg(&self.d_mw_blocks)
                .arg(&self.d_reach)
                .arg(&self.d_reach_mass)
                .arg(&self.d_mw_active)
                .arg(&gate)
                .arg(&self.use_mw_compact)
                .arg(&mut self.d_mw_normalized)
                .launch(LaunchConfig {
                    grid_dim: (count, 1, 1),
                    block_dim: (192, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
            #[cfg(all(test, feature = "preflop-research"))]
            super::PhaseEventTrace::mark(&mut self.phase_trace, &self.stream, "classify", p)?;
            self.stream
                .launch_builder(&self.f_multiway_clear_active)
                .arg(&mut r.table)
                .arg(&table_count)
                .launch(LaunchConfig {
                    grid_dim: (table_count.div_ceil(256), 1, 1),
                    block_dim: (256, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
            self.stream
                .launch_builder(&r.classify)
                .arg(&self.d_mw_work)
                .arg(&start)
                .arg(&self.d_mw_blocks)
                .arg(&self.d_reach_mass)
                .arg(&self.d_mw_active)
                .arg(&gate)
                .arg(&self.d_mw_normalized)
                .arg(&mut r.table)
                .arg(&mask)
                .arg(&mut r.aliases)
                .launch(LaunchConfig {
                    grid_dim: (count, 1, 1),
                    block_dim: (32, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
            let samples = self.mw_samples;
            for sample_start in (0..samples).step_by(self.mw_batch as usize) {
                let sample_count = self.mw_batch.min(samples - sample_start);
                #[cfg(all(test, feature = "preflop-research"))]
                super::PhaseEventTrace::mark(&mut self.phase_trace, &self.stream, "cdf", p)?;
                let static_done = if let Some(k) = self.static_cdf.as_ref() {
                    self.stream
                        .launch_builder(&k.writer)
                        .arg(&self.d_mw_work)
                        .arg(&start)
                        .arg(&self.d_mw_blocks)
                        .arg(&self.d_mw_order)
                        .arg(&self.d_mw_normalized)
                        .arg(&self.d_reach_mass)
                        .arg(&self.d_mw_active)
                        .arg(&gate)
                        .arg(&self.use_mw_compact)
                        .arg(&mut self.d_mw_cdf)
                        .arg(&sample_start)
                        .arg(&sample_count)
                        .arg(&self.mw_batch)
                        .arg(&r.aliases)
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
                    true
                } else {
                    false
                };
                if !static_done {
                    self.stream
                        .launch_builder(&r.cdf)
                        .arg(&self.d_mw_work)
                        .arg(&start)
                        .arg(&self.d_mw_blocks)
                        .arg(&self.d_mw_order)
                        .arg(&self.d_mw_normalized)
                        .arg(&self.d_reach_mass)
                        .arg(&self.d_mw_active)
                        .arg(&gate)
                        .arg(&self.use_mw_compact)
                        .arg(&mut self.d_mw_cdf)
                        .arg(&sample_start)
                        .arg(&sample_count)
                        .arg(&self.mw_batch)
                        .arg(&r.aliases)
                        .launch(LaunchConfig {
                            grid_dim: (count, sample_count.div_ceil(4), 1),
                            block_dim: (128, 1, 1),
                            shared_mem_bytes: 0,
                        })
                        .map_err(e)?;
                }
                #[cfg(all(test, feature = "preflop-research"))]
                super::PhaseEventTrace::mark(
                    &mut self.phase_trace,
                    &self.stream,
                    "coupled_terminals",
                    p,
                )?;
                let static_done = if let Some(k) = self.static_cdf.as_ref() {
                    self.stream
                        .launch_builder(&k.terminal)
                        .arg(&self.d_mw_terms)
                        .arg(&p)
                        .arg(&self.np)
                        .arg(&self.d_live)
                        .arg(&self.d_pots)
                        .arg(&self.d_inv)
                        .arg(&self.d_reach_src)
                        .arg(&self.d_mw_prob)
                        .arg(&self.d_mw_slots)
                        .arg(&self.d_mw_compact)
                        .arg(&self.mw_union_slots)
                        .arg(&self.use_mw_compact)
                        .arg(&self.d_mw_cdf)
                        .arg(&k.hand)
                        .arg(&self.d_mw_upper)
                        .arg(&sample_start)
                        .arg(&sample_count)
                        .arg(&self.mw_batch)
                        .arg(&samples)
                        .arg(&self.d_val_slot)
                        .arg(&mut self.d_val)
                        .arg(&r.aliases)
                        .arg(&k.stride)
                        .arg(&k.offsets)
                        .arg(&0i32)
                        .launch(LaunchConfig {
                            block_dim: (192, 1, 1),
                            ..Self::cfg(self.mw_nterms)
                        })
                        .map_err(e)?;
                    true
                } else {
                    false
                };
                if !static_done {
                    self.stream
                        .launch_builder(&r.terminal)
                        .arg(&self.d_mw_terms)
                        .arg(&p)
                        .arg(&self.np)
                        .arg(&self.d_live)
                        .arg(&self.d_pots)
                        .arg(&self.d_inv)
                        .arg(&self.d_reach_src)
                        .arg(&self.d_mw_prob)
                        .arg(&self.d_mw_slots)
                        .arg(&self.d_mw_compact)
                        .arg(&self.mw_union_slots)
                        .arg(&self.use_mw_compact)
                        .arg(&self.d_mw_cdf)
                        .arg(&self.d_mw_lower)
                        .arg(&self.d_mw_upper)
                        .arg(&sample_start)
                        .arg(&sample_count)
                        .arg(&self.mw_batch)
                        .arg(&samples)
                        .arg(&self.d_val_slot)
                        .arg(&mut self.d_val)
                        .arg(&r.aliases)
                        .launch(LaunchConfig {
                            block_dim: (192, 1, 1),
                            ..Self::cfg(self.mw_nterms)
                        })
                        .map_err(e)?;
                }
            }
        }
        Ok(())
    }
}
#[cfg(all(test, feature = "preflop-research"))]
mod tests;

#[cfg(test)]
mod line_ending_tests {
    use super::*;

    /// A Windows checkout with CRLF gives the same program as an LF one.
    #[test]
    fn kernel_source_does_not_depend_on_line_endings() {
        let kernels = lf(include_str!("../kernels.cu"));
        let reuse = lf(include_str!("exact_reuse.cu"));
        let crlf = |s: &str| s.replace('\n', "\r\n");
        for unrolled in [false, true] {
            let from_lf = rewritten(&kernels, &reuse, unrolled).unwrap();
            let from_crlf = rewritten(&crlf(&kernels), &crlf(&reuse), unrolled).unwrap();
            assert!(!from_crlf.contains('\r'));
            assert!(from_lf == from_crlf);
        }
        // the rewrite that panicked on CRLF (issue 324)
        let program = rewritten(&crlf(&kernels), &crlf(&reuse), true).unwrap();
        static_cdf::integrated(&program).unwrap();
    }
}
