//! A leaf net on the card (net.cu): the weights of every ensemble member and
//! the scratch of one chunk of terminals. The two learned refreshes share it:
//! leafnet.rs (flops two players see) and leaf3.rs (three). Each writes its
//! features into `d_feat` and marks the reached terminals in `d_active`,
//! calls `run`, and turns the members' summed output `d_out` into corrections.
use super::{super::leafnet::MemberRef, *};

/// Most terminals in one chunk: keeps the scratch to 20 to 30 MB on trees
/// with hundreds of thousands of learned terminals.
const CHUNK_MAX: usize = 2048;

struct Layer {
    rows: usize,
    cols: usize,
    d_w: CudaSlice<f32>,
    d_b: CudaSlice<f32>,
}

struct Member {
    in_dim: usize,
    d_mu: CudaSlice<f32>,
    d_sd: CudaSlice<f32>,
    layers: Vec<Layer>,
}

pub(super) struct NetGpu {
    f_normalize: CudaFunction,
    f_linear: CudaFunction,
    feat_dim: usize,
    members: Vec<Member>,
    /// Terminals a chunk holds.
    pub(super) chunk: usize,
    /// Per terminal of the chunk: 1 when the players reach it, else 0.
    pub(super) d_active: CudaSlice<u32>,
    /// The features, [terminal][feat_dim].
    pub(super) d_feat: CudaSlice<f32>,
    d_buf_a: CudaSlice<f32>,
    d_buf_b: CudaSlice<f32>,
    /// The members' summed output, [terminal][outputs].
    pub(super) d_out: CudaSlice<f32>,
}

/// The widest row a layer reads or writes.
fn widest(members: &[MemberRef], out_dim: usize) -> usize {
    members
        .iter()
        .flat_map(|m| {
            m.layers
                .iter()
                .flat_map(|l| [l.rows, l.cols])
                .chain([m.mu.len()])
        })
        .fold(out_dim, usize::max)
}

impl NetGpu {
    /// Terminals in a chunk of a game with `terminals` learned ones.
    pub(super) fn chunk_of(terminals: usize) -> usize {
        terminals.clamp(1, CHUNK_MAX)
    }

    /// Device bytes of the weights and one chunk's scratch.
    pub(super) fn bytes(
        members: &[MemberRef],
        feat_dim: usize,
        out_dim: usize,
        terminals: usize,
    ) -> usize {
        let chunk = Self::chunk_of(terminals);
        let weights: usize = members
            .iter()
            .map(|m| {
                let layers: usize = m.layers.iter().map(|l| l.w.len() + l.b.len()).sum();
                m.mu.len() + m.sd.len() + layers
            })
            .sum();
        let scratch = chunk * (1 + feat_dim + 2 * widest(members, out_dim) + out_dim);
        (weights + scratch) * 4
    }

    pub(super) fn new(
        ctx: &Arc<CudaContext>,
        stream: &Arc<CudaStream>,
        members: &[MemberRef],
        feat_dim: usize,
        out_dim: usize,
        terminals: usize,
        arch: &'static str,
    ) -> Result<Self, String> {
        static PTX: std::sync::OnceLock<Result<crate::device::nvrtc::Ptx, String>> =
            std::sync::OnceLock::new();
        let ptx = PTX
            .get_or_init(|| {
                crate::device::nvrtc::compile_ptx_with_opts(
                    include_str!("net.cu"),
                    crate::device::nvrtc::CompileOptions {
                        arch: Some(arch),
                        ..Default::default()
                    },
                )
                .map_err(e)
            })
            .clone()?;
        let module = ctx.load_module(ptx).map_err(e)?;
        let chunk = Self::chunk_of(terminals);
        let width = widest(members, out_dim);
        let members = members
            .iter()
            .map(|m| {
                let layers = m
                    .layers
                    .iter()
                    .map(|l| {
                        Ok(Layer {
                            rows: l.rows,
                            cols: l.cols,
                            d_w: stream.clone_htod(l.w).map_err(e)?,
                            d_b: stream.clone_htod(l.b).map_err(e)?,
                        })
                    })
                    .collect::<Result<_, String>>()?;
                Ok(Member {
                    in_dim: m.mu.len(),
                    d_mu: stream.clone_htod(m.mu).map_err(e)?,
                    d_sd: stream.clone_htod(m.sd).map_err(e)?,
                    layers,
                })
            })
            .collect::<Result<_, String>>()?;
        let floats = |len: usize| stream.alloc_zeros::<f32>(len).map_err(e);
        Ok(Self {
            f_normalize: module.load_function("pf_net_normalize").map_err(e)?,
            f_linear: module.load_function("pf_net_linear").map_err(e)?,
            feat_dim,
            members,
            chunk,
            d_active: stream.alloc_zeros::<u32>(chunk).map_err(e)?,
            d_feat: floats(chunk * feat_dim)?,
            d_buf_a: floats(chunk * width)?,
            d_buf_b: floats(chunk * width)?,
            d_out: floats(chunk * out_dim)?,
        })
    }

    /// How many nets `d_out` sums; the output is their mean.
    pub(super) fn members(&self) -> i32 {
        self.members.len() as i32
    }

    /// Run every member on the chunk's first `count` feature rows and leave
    /// the sum of their outputs in `d_out`.
    pub(super) fn run(&mut self, stream: &Arc<CudaStream>, count: usize) -> Result<(), String> {
        let Self {
            f_normalize,
            f_linear,
            feat_dim,
            members,
            d_active,
            d_feat,
            d_buf_a,
            d_buf_b,
            d_out,
            ..
        } = self;
        let (rows, feat_dim) = (count as u32, *feat_dim as i32);
        for (mi, member) in members.iter().enumerate() {
            let in_dim = member.in_dim as i32;
            unsafe {
                stream
                    .launch_builder(f_normalize)
                    .arg(&*d_active)
                    .arg(&*d_feat)
                    .arg(&member.d_mu)
                    .arg(&member.d_sd)
                    .arg(&rows)
                    .arg(&feat_dim)
                    .arg(&in_dim)
                    .arg(&mut *d_buf_a)
                    .launch(LaunchConfig {
                        grid_dim: (rows, 1, 1),
                        block_dim: (256, 1, 1),
                        shared_mem_bytes: 0,
                    })
                    .map_err(e)?;
            }
            let (mut src, mut dst) = (&mut *d_buf_a, &mut *d_buf_b);
            for (li, layer) in member.layers.iter().enumerate() {
                let last = li + 1 == member.layers.len();
                let (m, k, n) = (count as i32, layer.rows as i32, layer.cols as i32);
                let relu = i32::from(!last);
                let accumulate = i32::from(last && mi > 0);
                let out = if last { &mut *d_out } else { &mut *dst };
                unsafe {
                    stream
                        .launch_builder(f_linear)
                        .arg(&*src)
                        .arg(&layer.d_w)
                        .arg(&layer.d_b)
                        .arg(out)
                        .arg(&m)
                        .arg(&k)
                        .arg(&n)
                        .arg(&relu)
                        .arg(&accumulate)
                        .launch(LaunchConfig {
                            grid_dim: ((layer.cols as u32).div_ceil(64), rows.div_ceil(64), 1),
                            block_dim: (16, 16, 1),
                            shared_mem_bytes: 0,
                        })
                        .map_err(e)?;
                }
                std::mem::swap(&mut src, &mut dst);
            }
        }
        Ok(())
    }
}
