//! The payout net on the card (leaf_icm.cu): a refresh of the heads-up
//! learned flops (leafnet.rs) runs it between the leaf net and the
//! corrections, when the game has one (preflop/leaf_icm.rs, the reference).
use std::sync::Mutex;

use super::{
    super::leaf_icm::{card_inputs, pool_weight, PayoutNet, PER_SIDE},
    super::leaf_model::LeafPayouts,
    *,
};

/// What the card reads of one learned flop.
const PER_FLOP: usize = 2 * PER_SIDE;

pub(super) struct PayoutGpu {
    f: CudaFunction,
    /// The net the weights on the card came from.
    source: Arc<PayoutNet>,
    members: i32,
    d_flops: CudaSlice<f32>,
    d_weights: CudaSlice<f32>,
    d_cards: CudaSlice<f32>,
}

/// The members' weights in the kernel's order, and their layer sizes.
fn pack(net: &PayoutNet) -> Result<(Vec<f32>, usize, usize), String> {
    let first = net.members.first().ok_or("a payout net without members")?;
    let (width, pool) = (first.hand[0].cols, first.hand[1].cols);
    let mut out = Vec::new();
    for m in &net.members {
        let sizes = [&m.hand[0], &m.hand[1], &m.head[0], &m.head[1]].map(|l| l.cols);
        if sizes != [width, pool, width, width] {
            return Err(format!("layer sizes {sizes:?} are not for the card"));
        }
        for l in m.hand.iter().chain(&m.head) {
            out.extend_from_slice(&l.w);
            out.extend_from_slice(&l.b);
        }
    }
    Ok((out, width, pool))
}

/// Layer sizes of the shipped net, for the check of AMD cards.
#[cfg(feature = "rocm")]
pub(super) const SHIPPED: (usize, usize) = (64, 24);

/// The kernel's text for a net's layer sizes.
pub(super) fn kernel_source(width: usize, pool: usize) -> String {
    format!(
        "#define WIDTH {width}\n#define POOL {pool}\n{}",
        include_str!("leaf_icm.cu")
    )
}

/// The compiled kernel for a net's layer sizes.
fn ptx(width: usize, pool: usize, arch: &'static str) -> Result<crate::device::nvrtc::Ptx, String> {
    static DONE: Mutex<Vec<((usize, usize), crate::device::nvrtc::Ptx)>> = Mutex::new(Vec::new());
    let mut done = DONE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((_, ptx)) = done.iter().find(|(k, _)| *k == (width, pool)) {
        return Ok(ptx.clone());
    }
    let ptx = crate::device::nvrtc::compile_ptx_with_opts(
        kernel_source(width, pool),
        crate::device::nvrtc::CompileOptions {
            arch: Some(arch),
            ..Default::default()
        },
    )
    .map_err(e)?;
    done.push(((width, pool), ptx.clone()));
    Ok(ptx)
}

impl PayoutGpu {
    pub(super) fn bytes(p: &LeafPayouts) -> usize {
        let weights: usize = p
            .net
            .members
            .iter()
            .flat_map(|m| m.hand.iter().chain(&m.head))
            .map(|l| l.w.len() + l.b.len())
            .sum();
        (p.flops.len() * PER_FLOP + weights + NUM_CLASSES * 7) * 4
    }

    pub(super) fn new(
        ctx: &Arc<CudaContext>,
        stream: &Arc<CudaStream>,
        p: &LeafPayouts,
        arch: &'static str,
    ) -> Result<Self, String> {
        let (weights, width, pool) = pack(&p.net)?;
        let module = ctx.load_module(ptx(width, pool, arch)?).map_err(e)?;
        let flops: Vec<f32> = p.flops.iter().flat_map(|f| f.numbers()).collect();
        let cards: Vec<f32> = (0..NUM_CLASSES)
            .flat_map(|h| card_inputs(h).into_iter().chain([pool_weight(h)]))
            .collect();
        Ok(Self {
            f: module.load_function("pf_leaf_icm").map_err(e)?,
            source: p.net.clone(),
            members: p.net.members.len() as i32,
            d_flops: stream.clone_htod(&flops).map_err(e)?,
            d_weights: stream.clone_htod(&weights).map_err(e)?,
            d_cards: stream.clone_htod(&cards).map_err(e)?,
        })
    }

    pub(super) fn is(&self, net: &Arc<PayoutNet>) -> bool {
        Arc::ptr_eq(&self.source, net)
    }

    /// The payout corrections of the chunk's flops `start..start + count`
    /// into `shift`: added to what is there with `add`, else in its place.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run(
        &self,
        stream: &Arc<CudaStream>,
        net: &net::NetGpu,
        room: &crate::device::driver::CudaView<'_, f32>,
        start: usize,
        count: usize,
        add: bool,
        shift: &mut CudaSlice<f32>,
    ) -> Result<(), String> {
        let flops = self
            .d_flops
            .slice(start * PER_FLOP..(start + count) * PER_FLOP);
        let (rows, leaf_members, add) = (count as u32, net.members(), i32::from(add));
        unsafe {
            stream
                .launch_builder(&self.f)
                .arg(&net.d_active)
                .arg(&net.d_feat)
                .arg(&net.d_out)
                .arg(room)
                .arg(&flops)
                .arg(&self.d_weights)
                .arg(&self.d_cards)
                .arg(&rows)
                .arg(&self.members)
                .arg(&leaf_members)
                .arg(&add)
                .arg(shift)
                .launch(LaunchConfig {
                    grid_dim: (rows, 1, 1),
                    block_dim: (192, 1, 1),
                    shared_mem_bytes: 0,
                })
                .map_err(e)?;
        }
        Ok(())
    }
}

#[cfg(all(test, feature = "rocm"))]
#[test]
fn the_check_compiles_the_shipped_nets_sizes() {
    let (_, width, pool) = pack(&PayoutNet::load_shipped("v1").unwrap()).unwrap();
    assert_eq!((width, pool), SHIPPED);
}
