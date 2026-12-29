//! Host paging of turn groups: the regrets and strategy sums of
//! the groups `GpuPlan::page` flags live in page-locked host memory in the
//! compact host layout, and pass through two device windows while their
//! sweep runs. Two copy streams (host to device, device to host) and events
//! give a double-buffered pipeline: while the compute stream sweeps paged
//! group k in one window, the next paged group's arenas are uploaded into
//! the other window as soon as its previous occupant's download is done.
//!
//! Per traverser-p sweep a paged group uploads both players' regrets (the
//! down sweep plays both) and the traverser's strategy sums, and downloads
//! the traverser's regrets and strategy sums (the up sweep updates them);
//! an evaluation sweep uploads both strategy sums and downloads nothing.
//! The kernels read exactly the values the resident layout holds, so the
//! arithmetic is unchanged bit for bit.
//!
//! Every sweep forks the copy streams off the compute stream at its start
//! and joins them back at its end, so a sweep is self-contained (and can be
//! captured into a CUDA graph like any other sweep: memcpy nodes from the
//! pinned images, event dependencies across the three streams).
//!
//! Lifetime: the device arenas' frees are not ordered against the copy
//! streams (the solver runs with cudarc's event tracking off), so nothing
//! that a copy may still read or write is released before [`Pager::drain`]
//! has waited for all three streams: `GpuSolver`'s `Drop` drains first, a
//! sweep that stopped on an error (forked, never joined) is drained before
//! the next one starts, and the post-solve readouts drain before they touch
//! an image.

use super::plan::PageLayout;
#[cfg(feature = "gpu")]
use super::{e, PinnedBuf};
#[cfg(feature = "gpu")]
use cudarc::driver::{sys, CudaContext, CudaEvent, CudaStream};
#[cfg(feature = "gpu")]
use std::cell::{Cell, RefCell};
use std::sync::Arc;

#[cfg(not(feature = "gpu"))]
pub(super) use none::Pager;

/// What a paged sweep moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PageKind {
    /// CFR sweep of traverser p: up R0, R1, S_p; down R_p, S_p.
    Iterate(usize),
    /// Evaluation: up S0, S1; down nothing.
    Eval,
}

#[cfg(feature = "gpu")]
impl PageKind {
    /// (which, player) uploaded; which: 0 regrets, 1 strategy sums.
    fn uploads(self) -> &'static [(usize, usize)] {
        match self {
            PageKind::Iterate(0) => &[(0, 0), (0, 1), (1, 0)],
            PageKind::Iterate(_) => &[(0, 0), (0, 1), (1, 1)],
            PageKind::Eval => &[(1, 0), (1, 1)],
        }
    }

    fn downloads(self) -> &'static [(usize, usize)] {
        match self {
            PageKind::Iterate(0) => &[(0, 0), (1, 0)],
            PageKind::Iterate(_) => &[(0, 1), (1, 1)],
            PageKind::Eval => &[],
        }
    }
}

/// Event timing of one eagerly issued iteration (`GpuSolver::iterate_timed`).
#[derive(Clone, Copy, Debug, Default, serde::Serialize)]
pub struct PageTiming {
    /// Wall time of the iteration on the compute stream.
    pub iter_ms: f64,
    /// Time the compute stream waited for transfers.
    pub stall_ms: f64,
    /// iter_ms - stall_ms: kernel time.
    pub compute_ms: f64,
    /// Copy-engine busy time per direction (sum over transfer batches).
    pub h2d_ms: f64,
    pub d2h_ms: f64,
    pub h2d_bytes: u64,
    pub d2h_bytes: u64,
}

impl PageTiming {
    pub fn h2d_gbps(&self) -> f64 {
        if self.h2d_ms > 0.0 {
            self.h2d_bytes as f64 / self.h2d_ms / 1e6
        } else {
            0.0
        }
    }

    pub fn d2h_gbps(&self) -> f64 {
        if self.d2h_ms > 0.0 {
            self.d2h_bytes as f64 / self.d2h_ms / 1e6
        } else {
            0.0
        }
    }

    /// Share of the transfer time (both directions) during which the compute
    /// stream was not waiting: transfers hidden behind kernels.
    pub fn hidden(&self) -> f64 {
        let t = self.h2d_ms + self.d2h_ms;
        if t > 0.0 {
            (1.0 - self.stall_ms / t).clamp(0.0, 1.0)
        } else {
            1.0
        }
    }

    /// Time two or more of {kernels, upload, download} ran at once.
    pub fn overlap_ms(&self) -> f64 {
        (self.compute_ms + self.h2d_ms + self.d2h_ms - self.iter_ms).max(0.0)
    }

    pub fn add(&mut self, o: &PageTiming) {
        self.iter_ms += o.iter_ms;
        self.stall_ms += o.stall_ms;
        self.compute_ms += o.compute_ms;
        self.h2d_ms += o.h2d_ms;
        self.d2h_ms += o.d2h_ms;
        self.h2d_bytes += o.h2d_bytes;
        self.d2h_bytes += o.d2h_bytes;
    }
}

/// Timing events of one iteration: (start, end) pairs.
#[cfg(feature = "gpu")]
#[derive(Default)]
struct Timer {
    iter: Vec<CudaEvent>,
    stall: Vec<(CudaEvent, CudaEvent)>,
    h2d: Vec<(CudaEvent, CudaEvent, u64)>,
    d2h: Vec<(CudaEvent, CudaEvent, u64)>,
}

#[cfg(feature = "gpu")]
pub(super) struct Pager {
    ctx: Arc<CudaContext>,
    /// The solver's compute stream (drained with the copy streams).
    cs: Arc<CudaStream>,
    h2d: Arc<CudaStream>,
    d2h: Arc<CudaStream>,
    pub(super) layout: PageLayout,
    /// Per sweep: index into `layout.groups` when the sweep's group is paged.
    of_sweep: Vec<Option<usize>>,
    /// Paged host images [which][player] (regrets, strategy sums).
    host: [[Option<PinnedBuf>; 2]; 2],
    /// Device arenas [which][player] (raw pointers).
    dev: [[u64; 2]; 2],
    ev_fork: CudaEvent,
    ev_up: [CudaEvent; 2],
    ev_done: [CudaEvent; 2],
    ev_dl: [CudaEvent; 2],
    ev_join: [CudaEvent; 2],
    timer: RefCell<Option<Timer>>,
    /// A sweep forked the copy streams (`begin`) and has not joined them
    /// (`end`) yet: set while a sweep is issued, left set when it stopped
    /// on an error.
    open: Cell<bool>,
}

// The pinned images and events are owned and only used under &mut / the
// solver's single-threaded stream discipline (like the rest of GpuSolver).
#[cfg(feature = "gpu")]
unsafe impl Send for Pager {}

#[cfg(feature = "gpu")]
impl Pager {
    /// `dev`: the device arenas [which][player].
    pub(super) fn new(
        ctx: &Arc<crate::device::driver::CudaContext>,
        cs: &Arc<crate::device::driver::CudaStream>,
        layout: PageLayout,
        sweeps: usize,
        dev: [[u64; 2]; 2],
    ) -> Result<Pager, String> {
        let shared = ctx;
        #[cfg(feature = "rocm")]
        let (
            crate::device::driver::CudaContext::Nvidia(ctx),
            crate::device::driver::CudaStream::Nvidia(cs),
        ) = (&**ctx, &**cs)
        else {
            return Err("Host paging needs an NVIDIA card".into());
        };
        let a = layout.arenas;
        let mut host: [[Option<PinnedBuf>; 2]; 2] = Default::default();
        for images in host.iter_mut() {
            for (p, image) in images.iter_mut().enumerate() {
                let mut buf = PinnedBuf::new(shared, a.paged[p].max(1))?;
                // page-locked memory is not zeroed; fresh arenas are
                use rayon::prelude::*;
                buf.as_mut_slice()
                    .par_chunks_mut(1 << 20)
                    .for_each(|c| c.fill(0.0));
                *image = Some(buf);
            }
        }
        let mut of_sweep = vec![None; sweeps];
        for (j, g) in layout.groups.iter().enumerate() {
            of_sweep[g.sweep] = Some(j);
        }
        let ev = || ctx.new_event(None).map_err(e);
        Ok(Pager {
            ctx: ctx.clone(),
            cs: cs.clone(),
            h2d: ctx.new_stream().map_err(e)?,
            d2h: ctx.new_stream().map_err(e)?,
            layout,
            of_sweep,
            host,
            dev,
            ev_fork: ev()?,
            ev_up: [ev()?, ev()?],
            ev_done: [ev()?, ev()?],
            ev_dl: [ev()?, ev()?],
            ev_join: [ev()?, ev()?],
            timer: RefCell::new(None),
            open: Cell::new(false),
        })
    }

    fn timing_event(&self, stream: &CudaStream) -> Result<CudaEvent, String> {
        stream
            .record_event(Some(sys::CUevent_flags::CU_EVENT_DEFAULT))
            .map_err(e)
    }

    fn device_ptr(&self, which: usize, p: usize, window: usize) -> u64 {
        let a = &self.layout.arenas;
        self.dev[which][p] + ((a.resident[p] + window * a.window[p]) * 4) as u64
    }

    fn upload(&self, j: usize, kind: PageKind, wait: Option<&CudaEvent>) -> Result<(), String> {
        let g = &self.layout.groups[j];
        if let Some(ev) = wait {
            self.h2d.wait(ev).map_err(e)?;
        }
        let mut t = self.timer.borrow_mut();
        let start = match t.as_ref() {
            Some(_) => Some(self.timing_event(&self.h2d)?),
            None => None,
        };
        let mut bytes = 0u64;
        for &(which, p) in kind.uploads() {
            if g.len[p] == 0 {
                continue;
            }
            // like downloads, a pointer into the image's own allocation:
            // no slice of an image the copy engine may be writing elsewhere
            let src = self.host[which][p]
                .as_ref()
                .unwrap()
                .read_ptr(g.host_start[p], g.len[p]);
            unsafe {
                sys::cuMemcpyHtoDAsync_v2(
                    self.device_ptr(which, p, g.window),
                    src.cast(),
                    g.len[p] * 4,
                    self.h2d.cu_stream(),
                )
            }
            .result()
            .map_err(e)?;
            bytes += g.len[p] as u64 * 4;
        }
        if let (Some(t), Some(start)) = (t.as_mut(), start) {
            t.h2d.push((start, self.timing_event(&self.h2d)?, bytes));
        }
        self.ev_up[g.window].record(&self.h2d).map_err(e)
    }

    /// Start of a sweep: fork the copy streams off the compute stream and
    /// upload the first two paged groups (one per window).
    pub(super) fn begin(&self, kind: PageKind) -> Result<(), String> {
        self.settle()?; // entry points settle first; this covers direct callers
        self.open.set(true);
        self.ev_fork.record(&self.cs).map_err(e)?;
        self.h2d.wait(&self.ev_fork).map_err(e)?;
        self.d2h.wait(&self.ev_fork).map_err(e)?;
        for j in 0..self.layout.groups.len().min(2) {
            self.upload(j, kind, None)?;
        }
        Ok(())
    }

    /// Before sweep s: wait for its group's upload.
    pub(super) fn before(&self, s: usize) -> Result<(), String> {
        let cs = &self.cs;
        let Some(j) = self.of_sweep[s] else {
            return Ok(());
        };
        let w = self.layout.groups[j].window;
        let mut t = self.timer.borrow_mut();
        let start = match t.as_ref() {
            Some(_) => Some(self.timing_event(cs)?),
            None => None,
        };
        cs.wait(&self.ev_up[w]).map_err(e)?;
        if let (Some(t), Some(start)) = (t.as_mut(), start) {
            t.stall.push((start, self.timing_event(cs)?));
        }
        Ok(())
    }

    /// After sweep s: download what it updated, then refill its window with
    /// the paged group two ahead.
    pub(super) fn after(&self, s: usize, kind: PageKind) -> Result<(), String> {
        let cs = &self.cs;
        let Some(j) = self.of_sweep[s] else {
            return Ok(());
        };
        let g = &self.layout.groups[j];
        let w = g.window;
        self.ev_done[w].record(cs).map_err(e)?;
        let downloads = kind.downloads();
        if !downloads.is_empty() {
            self.d2h.wait(&self.ev_done[w]).map_err(e)?;
            let mut t = self.timer.borrow_mut();
            let start = match t.as_ref() {
                Some(_) => Some(self.timing_event(&self.d2h)?),
                None => None,
            };
            let mut bytes = 0u64;
            for &(which, p) in downloads {
                if g.len[p] == 0 {
                    continue;
                }
                // the destination comes from the pinned image's own
                // allocation (`PinnedBuf::write_ptr`), not from a slice of
                // it: the copy engine is its only writer while the solve
                // runs, and the host reads the image only after `drain`
                let dst = self.host[which][p]
                    .as_ref()
                    .unwrap()
                    .write_ptr(g.host_start[p], g.len[p]);
                unsafe {
                    sys::cuMemcpyDtoHAsync_v2(
                        dst.cast(),
                        self.device_ptr(which, p, w),
                        g.len[p] * 4,
                        self.d2h.cu_stream(),
                    )
                }
                .result()
                .map_err(e)?;
                bytes += g.len[p] as u64 * 4;
            }
            if let (Some(t), Some(start)) = (t.as_mut(), start) {
                t.d2h.push((start, self.timing_event(&self.d2h)?, bytes));
            }
            drop(t);
            self.ev_dl[w].record(&self.d2h).map_err(e)?;
        }
        if j + 2 < self.layout.groups.len() {
            let free = if downloads.is_empty() {
                &self.ev_done[w]
            } else {
                &self.ev_dl[w]
            };
            self.upload(j + 2, kind, Some(free))?;
        }
        Ok(())
    }

    /// End of a sweep: join the copy streams back into the compute stream.
    pub(super) fn end(&self) -> Result<(), String> {
        let cs = &self.cs;
        self.ev_join[0].record(&self.h2d).map_err(e)?;
        self.ev_join[1].record(&self.d2h).map_err(e)?;
        let mut t = self.timer.borrow_mut();
        let start = match t.as_ref() {
            Some(_) => Some(self.timing_event(cs)?),
            None => None,
        };
        cs.wait(&self.ev_join[0]).map_err(e)?;
        cs.wait(&self.ev_join[1]).map_err(e)?;
        if let (Some(t), Some(start)) = (t.as_mut(), start) {
            t.stall.push((start, self.timing_event(cs)?));
        }
        self.open.set(false);
        Ok(())
    }

    pub(super) fn synchronize(&self) -> Result<(), String> {
        self.h2d.synchronize().map_err(e)?;
        self.d2h.synchronize().map_err(e)
    }

    /// Before new paged work (an eager sweep, a graph launch or capture):
    /// if the last sweep stopped on an error with copies in flight, wait
    /// for them, so no copy of it overlaps the next sweep's.
    pub(super) fn settle(&self) -> Result<(), String> {
        if self.open.get() {
            self.drain()?;
        }
        Ok(())
    }

    /// A sweep forked the copy streams and did not join them (tests).
    #[cfg(test)]
    pub(super) fn sweep_open(&self) -> bool {
        self.open.get()
    }

    /// Wait for everything queued on the compute stream and both copy
    /// streams: afterwards no copy reads or writes a pinned image or a
    /// device window, so either can be read or released. Waits on all three
    /// even when one reports an error (the first error is returned).
    pub(super) fn drain(&self) -> Result<(), String> {
        let _ = self.ctx.bind_to_thread();
        let r = [
            self.cs.synchronize(),
            self.h2d.synchronize(),
            self.d2h.synchronize(),
        ];
        self.open.set(false);
        // a timed iteration that stopped on an error left its timer running
        self.timer.replace(None);
        r.into_iter()
            .collect::<Result<Vec<()>, _>>()
            .map(drop)
            .map_err(e)
    }

    /// Start timing (the next sweeps until `stop_timer`).
    pub(super) fn start_timer(&self) -> Result<(), String> {
        let t = Timer {
            iter: vec![self.timing_event(&self.cs)?],
            ..Default::default()
        };
        *self.timer.borrow_mut() = Some(t);
        Ok(())
    }

    pub(super) fn stop_timer(&self) -> Result<PageTiming, String> {
        let cs = &self.cs;
        let end = self.timing_event(cs)?;
        let mut t = self.timer.borrow_mut().take().ok_or("timer not started")?;
        t.iter.push(end);
        cs.synchronize().map_err(e)?;
        self.synchronize()?;
        let ms = |a: &CudaEvent, b: &CudaEvent| a.elapsed_ms(b).map(|x| x as f64).map_err(e);
        let mut r = PageTiming {
            iter_ms: ms(&t.iter[0], &t.iter[1])?,
            ..Default::default()
        };
        for (a, b) in &t.stall {
            r.stall_ms += ms(a, b)?;
        }
        for (a, b, n) in &t.h2d {
            r.h2d_ms += ms(a, b)?;
            r.h2d_bytes += n;
        }
        for (a, b, n) in &t.d2h {
            r.d2h_ms += ms(a, b)?;
            r.d2h_bytes += n;
        }
        r.compute_ms = (r.iter_ms - r.stall_ms).max(0.0);
        Ok(r)
    }

    /// The paged strategy-sum image of player p, kept alive with the
    /// context (moved into the compact host store by `finish_compact`).
    pub(super) fn take_strategy(&mut self, p: usize) -> Result<PinnedArena, String> {
        self.drain()?;
        Ok(PinnedArena {
            buf: self.host[1][p].take(),
            len: self.layout.arenas.paged[p],
            ctx: self.ctx.clone(),
        })
    }

    /// Free the paged regret images (not needed after the solve).
    pub(super) fn drop_regrets(&mut self) -> Result<(), String> {
        self.drain()?;
        self.host[0] = [None, None];
        Ok(())
    }

    /// The paged host image of (which, player), for tests and readouts
    /// (drained first).
    pub(super) fn image(&self, which: usize, p: usize) -> Result<&[f32], String> {
        self.drain()?;
        let len = self.layout.arenas.paged[p];
        Ok(self.host[which][p]
            .as_ref()
            .map_or(&[], |b| &b.as_slice()[..len]))
    }
}

#[cfg(feature = "gpu")]
impl Drop for Pager {
    fn drop(&mut self) {
        // no copy may still touch an image when its page-locked memory is
        // freed (the field drops after this)
        let _ = self.drain();
    }
}

/// A page-locked host image that keeps its CUDA context alive, so it can
/// outlive the device solver inside a `CompactStrategy`.
#[cfg(feature = "gpu")]
pub(super) struct PinnedArena {
    buf: Option<PinnedBuf>,
    len: usize,
    ctx: Arc<CudaContext>,
}

#[cfg(feature = "gpu")]
impl crate::compact::HostArena for PinnedArena {
    fn as_f32(&self) -> &[f32] {
        self.buf.as_ref().map_or(&[], |b| &b.as_slice()[..self.len])
    }
}

#[cfg(feature = "gpu")]
impl Drop for PinnedArena {
    fn drop(&mut self) {
        // free_host with the context current
        let _ = self.ctx.bind_to_thread();
        self.buf = None;
    }
}

/// A build for AMD cards alone: the names of the above and a `Pager` that
/// cannot exist, so that `GpuSolver` is one text for every build.
#[cfg(not(feature = "gpu"))]
mod none {
    use super::*;
    use crate::device::driver::{CudaContext, CudaStream};
    use std::convert::Infallible;

    pub struct Pager {
        pub layout: PageLayout,
        never: Infallible,
    }

    impl Pager {
        pub fn new(
            _: &Arc<CudaContext>,
            _: &Arc<CudaStream>,
            _: PageLayout,
            _sweeps: usize,
            _dev: [[u64; 2]; 2],
        ) -> Result<Pager, String> {
            Err("Host paging needs an NVIDIA card".into())
        }
        pub fn begin(&self, _: PageKind) -> Result<(), String> {
            match self.never {}
        }
        pub fn before(&self, _: usize) -> Result<(), String> {
            match self.never {}
        }
        pub fn after(&self, _: usize, _: PageKind) -> Result<(), String> {
            match self.never {}
        }
        pub fn end(&self) -> Result<(), String> {
            match self.never {}
        }
        pub fn settle(&self) -> Result<(), String> {
            match self.never {}
        }
        pub fn drain(&self) -> Result<(), String> {
            match self.never {}
        }
        pub fn synchronize(&self) -> Result<(), String> {
            match self.never {}
        }
        pub fn start_timer(&self) -> Result<(), String> {
            match self.never {}
        }
        pub fn stop_timer(&self) -> Result<PageTiming, String> {
            match self.never {}
        }
        pub fn take_strategy(&mut self, _: usize) -> Result<Vec<f32>, String> {
            match self.never {}
        }
        pub fn drop_regrets(&mut self) -> Result<(), String> {
            match self.never {}
        }
        pub fn image(&self, _which: usize, _p: usize) -> Result<&[f32], String> {
            match self.never {}
        }
        #[cfg(test)]
        pub fn sweep_open(&self) -> bool {
            match self.never {}
        }
    }
}
