//! Standalone hardware smoke test for GTOpen's dynamic AMD HIP + hipRTC backend.
//!
//! Run on Windows (with AMD HIP SDK / ROCm installed, e.g. RX 7800 XT):
//!   cargo run --release -p solver --features hip --example hip_smoke

use std::process::ExitCode;

use solver::gpu_rt::{
    CaptureMode, GpuContext, GpuModule, GraphInstantiateFlags, LaunchConfig, PinnedHostBuf,
    PushKernelArg as _,
};

const SYNTH_WARP32_KERNEL: &str = r#"
extern "C" __global__ void smoke_warp32_kernel(
    const float* __restrict__ src,
    float* __restrict__ dst_val,
    unsigned int* __restrict__ dst_all,
    int n,
    float scale)
{
    extern __shared__ float smem[];
    int tid = (int)threadIdx.x;
    if (tid >= n) return;
    int lane = tid & 31;

    float v = src[tid] * scale;
    smem[tid] = v;
    __syncthreads();

    float lds_read = smem[tid ^ 1];
    float bcast0 = __shfl_sync(0xffffffffu, v, 0);
    float up1 = __shfl_up_sync(0xffffffffu, (float)lane, 1);
    float dn1 = __shfl_down_sync(0xffffffffu, (float)lane, 1);
    float xr1 = __shfl_xor_sync(0xffffffffu, (float)lane, 1);

    dst_val[tid] = lds_read + bcast0 + up1 + dn1 + xr1;

    int all_half = __all_sync(0xffffffffu, (tid != 47) ? 1 : 0);
    int all_true = __all_sync(0xffffffffu, 1);
    dst_all[tid] = (all_half ? 1u : 0u) | (all_true ? 2u : 0u);
}
"#;

const GPU_KERNELS_CU: &str = include_str!("../src/gpu/kernels.cu");
const MW_KERNELS_CU: &str = include_str!("../src/multiway/kernels.cu");
const PF_KERNELS_CU: &str = include_str!("../src/preflop/kernels.cu");
const PF_ICM_CU: &str = include_str!("../src/preflop/gpu/icm.cu");
const PF_REMOVAL_CU: &str = include_str!("../src/preflop/gpu/removal.cu");
const PF_RNR_CU: &str = include_str!("../src/preflop/gpu/rnr.cu");

fn check_module_kernels(
    ctx: &std::sync::Arc<GpuContext>,
    unit_name: &str,
    source: &str,
    kernels: &[&str],
) -> Result<std::sync::Arc<GpuModule>, String> {
    let compiled = ctx
        .compile_kernel(unit_name, source)
        .map_err(|e| format!("{unit_name} compile failed: {e}"))?;
    let module = ctx
        .load_module(compiled)
        .map_err(|e| format!("{unit_name} load_module failed: {e}"))?;
    for &k in kernels {
        module
            .load_function(k)
            .map_err(|e| format!("{unit_name} load_function({k}) failed: {e}"))?;
    }
    println!(
        "[PASS] compiled & loaded {} ({} kernels)",
        unit_name,
        kernels.len()
    );
    Ok(module)
}

fn run() -> Result<(), String> {
    // 1. Device & runtime library discovery.
    let ctx = GpuContext::new_hip(0).map_err(|e| format!("GpuContext::new_hip(0): {e}"))?;
    let (hip_lib, rtc_lib) = ctx
        .hip_loaded_libraries()
        .ok_or_else(|| "expected HIP library paths".to_string())?;
    let name = ctx.device_name().map_err(|e| e.to_string())?;
    let (cc_maj, cc_min) = ctx.compute_capability().map_err(|e| e.to_string())?;
    let (free_b, total_b) = ctx.mem_get_info().map_err(|e| e.to_string())?;
    let graphs_supported = ctx.supports_graphs();

    println!("[INFO] amdhip64: {hip_lib}");
    println!("[INFO] hiprtc:   {rtc_lib}");
    println!("[INFO] device:   {name} (arch {cc_maj}.{cc_min})");
    println!(
        "[INFO] VRAM:     {:.1} MB free / {:.1} MB total",
        free_b as f64 / (1024.0 * 1024.0),
        total_b as f64 / (1024.0 * 1024.0)
    );
    println!("[INFO] graphs:   {graphs_supported}");
    println!("[PASS] HIP runtime initialized");

    let stream = ctx.new_stream().map_err(|e| format!("new_stream: {e}"))?;

    // 2. Device memory roundtrips, memset, DtoD, views, and pinned host DMA.
    let f32_in = [1.5f32, -2.25, 0.0, 42.125, -0.0001];
    let f32_dev = stream.clone_htod(&f32_in).map_err(|e| e.to_string())?;
    let f32_out: Vec<f32> = stream.clone_dtoh(&f32_dev).map_err(|e| e.to_string())?;
    if f32_out != f32_in {
        return Err(format!("f32 roundtrip mismatch: {f32_out:?} != {f32_in:?}"));
    }

    let u32_in = [0u32, 1, 0xdead_beef, u32::MAX];
    let u32_dev = stream.clone_htod(&u32_in).map_err(|e| e.to_string())?;
    let u32_out: Vec<u32> = stream.clone_dtoh(&u32_dev).map_err(|e| e.to_string())?;
    if u32_out != u32_in {
        return Err(format!("u32 roundtrip mismatch: {u32_out:?} != {u32_in:?}"));
    }

    let u64_in = [0u64, 1, 0x0123_4567_89ab_cdef, u64::MAX];
    let u64_dev = stream.clone_htod(&u64_in).map_err(|e| e.to_string())?;
    let u64_out: Vec<u64> = stream.clone_dtoh(&u64_dev).map_err(|e| e.to_string())?;
    if u64_out != u64_in {
        return Err(format!("u64 roundtrip mismatch: {u64_out:?} != {u64_in:?}"));
    }

    let i16_in = [i16::MIN, -7, 0, 1234, i16::MAX];
    let i16_dev = stream.clone_htod(&i16_in).map_err(|e| e.to_string())?;
    let i16_out: Vec<i16> = stream.clone_dtoh(&i16_dev).map_err(|e| e.to_string())?;
    if i16_out != i16_in {
        return Err(format!("i16 roundtrip mismatch: {i16_out:?} != {i16_in:?}"));
    }

    let mut zeroed = stream.clone_htod(&[9.0f32; 16]).map_err(|e| e.to_string())?;
    stream.memset_zeros(&mut zeroed).map_err(|e| e.to_string())?;
    let zero_out: Vec<f32> = stream.clone_dtoh(&zeroed).map_err(|e| e.to_string())?;
    if zero_out != vec![0.0f32; 16] {
        return Err(format!("memset_zeros mismatch: {zero_out:?}"));
    }

    let mut dtod_dst = stream.alloc_zeros::<u32>(4).map_err(|e| e.to_string())?;
    stream
        .memcpy_dtod(&u32_dev, &mut dtod_dst)
        .map_err(|e| e.to_string())?;
    let dtod_out: Vec<u32> = stream.clone_dtoh(&dtod_dst).map_err(|e| e.to_string())?;
    if dtod_out != u32_in {
        return Err(format!("memcpy_dtod mismatch: {dtod_out:?} != {u32_in:?}"));
    }

    let mut sliced = stream.clone_htod(&[10u32; 12]).map_err(|e| e.to_string())?;
    {
        let mut mid = sliced.slice_mut(3..8);
        stream
            .memcpy_htod(&[100u32, 101, 102, 103, 104], &mut mid)
            .map_err(|e| e.to_string())?;
    }
    let slice_read: Vec<u32> = stream
        .clone_dtoh(&sliced.slice(2..9))
        .map_err(|e| e.to_string())?;
    if slice_read != [10u32, 100, 101, 102, 103, 104, 10] {
        return Err(format!("slice roundtrip mismatch: {slice_read:?}"));
    }

    let mut pinned = PinnedHostBuf::new(&ctx, 1024).map_err(|e| e.to_string())?;
    for (i, v) in pinned.as_mut_slice().iter_mut().enumerate() {
        *v = (i as f32) * 0.5 - 12.25;
    }
    let pinned_dev = stream
        .clone_htod(pinned.as_slice())
        .map_err(|e| e.to_string())?;
    let mut pinned_back = PinnedHostBuf::new(&ctx, 1024).map_err(|e| e.to_string())?;
    stream
        .memcpy_dtoh(&pinned_dev, pinned_back.as_mut_slice())
        .map_err(|e| e.to_string())?;
    if pinned_back.as_slice() != pinned.as_slice() {
        return Err("PinnedHostBuf upload/download mismatch".to_string());
    }
    println!("[PASS] device HtoD/DtoH/memset/DtoD/slice/pinned transfers");

    // 3. Synthetic wave-32 shuffle + __all_sync + dynamic shared memory + view args.
    let synth_mod = check_module_kernels(
        &ctx,
        "smoke_warp32.cu",
        SYNTH_WARP32_KERNEL,
        &["smoke_warp32_kernel"],
    )?;
    let synth_fn = synth_mod
        .load_function("smoke_warp32_kernel")
        .map_err(|e| e.to_string())?;
    synth_fn
        .set_max_dynamic_shared_size(64 * 4)
        .map_err(|e| format!("set_max_dynamic_shared_size: {e}"))?;

    let mut src_host = vec![-777.0f32; 80];
    for i in 0..64 {
        src_host[8 + i] = 100.0 + (i as f32);
    }
    let src_backing = stream.clone_htod(&src_host).map_err(|e| e.to_string())?;
    let src_view = src_backing.slice(8..72);

    let mut dst_backing = stream
        .clone_htod(&vec![-999.0f32; 80])
        .map_err(|e| e.to_string())?;
    let mut dst_all = stream.alloc_zeros::<u32>(64).map_err(|e| e.to_string())?;
    let n_elems: i32 = 64;
    let scale: f32 = 2.0;

    {
        let mut dst_view = dst_backing.slice_mut(4..68);
        let mut launch = stream.launch_builder(&synth_fn);
        launch
            .arg(&src_view)
            .arg(&mut dst_view)
            .arg(&mut dst_all)
            .arg(&n_elems)
            .arg(&scale);
        unsafe {
            launch.launch(LaunchConfig {
                grid_dim: (1, 1, 1),
                block_dim: (64, 1, 1),
                shared_mem_bytes: 64 * 4,
            })
        }
        .map_err(|e| format!("smoke_warp32_kernel launch: {e}"))?;
    }
    stream.synchronize().map_err(|e| e.to_string())?;

    let dst_backing_host = stream.clone_dtoh(&dst_backing).map_err(|e| e.to_string())?;
    let dst_all_host = stream.clone_dtoh(&dst_all).map_err(|e| e.to_string())?;
    if !dst_backing_host[..4].iter().all(|&x| x == -999.0)
        || !dst_backing_host[68..].iter().all(|&x| x == -999.0)
    {
        return Err("sub-slice boundary guard corrupted outside dst_view".to_string());
    }
    for tid in 0..64usize {
        let lane = tid & 31;
        let subwarp_base = tid & !31;
        let lds_read = (100.0 + (tid ^ 1) as f32) * scale;
        let bcast0 = (100.0 + subwarp_base as f32) * scale;
        let up1 = if lane == 0 { 0.0 } else { (lane - 1) as f32 };
        let dn1 = if lane == 31 { 31.0 } else { (lane + 1) as f32 };
        let xr1 = (lane ^ 1) as f32;
        let expected_val = lds_read + bcast0 + up1 + dn1 + xr1;
        let actual_val = dst_backing_host[4 + tid];
        if actual_val.to_bits() != expected_val.to_bits() {
            return Err(format!(
                "warp32 value mismatch at tid={tid}: got {actual_val}, expected {expected_val}"
            ));
        }
        let expected_all = if tid < 32 { 3u32 } else { 2u32 };
        if dst_all_host[tid] != expected_all {
            return Err(format!(
                "__all_sync mismatch at tid={tid}: got {}, expected {expected_all}",
                dst_all_host[tid]
            ));
        }
    }
    println!("[PASS] synthetic wave-32 shuffles, __all_sync, dynamic LDS & sub-slice launch");

    // 4. Compile & load GTOpen's real .cu files via hipRTC.
    let hu_mod = check_module_kernels(
        &ctx,
        "gpu/kernels.cu",
        GPU_KERNELS_CU,
        &[
            "copy_root",
            "down_action",
            "down_chance",
            "up_fold",
            "up_show",
            "up_chance",
            "up_action",
            "up_action_eval",
            "fit_apply",
            "fit_dual",
            "rnr_mix",
            "restart_strat",
        ],
    )?;

    let mw_mod = check_module_kernels(
        &ctx,
        "multiway/kernels.cu",
        MW_KERNELS_CU,
        &[
            "mw_copy_root",
            "mw_down_action",
            "mw_up_fold",
            "mw_up_show",
            "mw_up_action",
            "mw_icm_order",
        ],
    )?;
    let mw_up_show = mw_mod.load_function("mw_up_show").map_err(|e| e.to_string())?;
    let mw_static_lds = mw_up_show.shared_size_bytes().map_err(|e| e.to_string())?;
    println!("[INFO] mw_up_show static shared_size_bytes = {mw_static_lds}");

    check_module_kernels(
        &ctx,
        "preflop/kernels.cu",
        PF_KERNELS_CU,
        &[
            "pf_init_root",
            "pf_down",
            "pf_reach_mass",
            "pf_multiway_cdf",
            "pf_terminal",
            "pf_up",
        ],
    )?;
    check_module_kernels(&ctx, "preflop/gpu/icm.cu", PF_ICM_CU, &["pf_icm_prepare"])?;
    check_module_kernels(
        &ctx,
        "preflop/gpu/removal.cu",
        PF_REMOVAL_CU,
        &["pf_removal_heads_up"],
    )?;
    check_module_kernels(&ctx, "preflop/gpu/rnr.cu", PF_RNR_CU, &["pf_rnr_mix"])?;

    // 5. Launch GTOpen's real `copy_root` kernel and check bit-exact output.
    let copy_root = hu_mod
        .load_function("copy_root")
        .map_err(|e| e.to_string())?;
    let nh0: usize = 1326;
    let nh1: usize = 900;
    let w0_host: Vec<f32> = (0..nh0).map(|i| (i as f32 + 1.0) * 0.125).collect();
    let w1_host: Vec<f32> = (0..nh1).map(|i| (i as f32 + 3.0) * 0.25).collect();
    let mut g_w0 = stream.clone_htod(&w0_host).map_err(|e| e.to_string())?;
    let mut g_w1 = stream.clone_htod(&w1_host).map_err(|e| e.to_string())?;
    let mut g_reach0 = stream.alloc_zeros::<f32>(nh0).map_err(|e| e.to_string())?;
    let mut g_reach1 = stream.alloc_zeros::<f32>(nh1).map_err(|e| e.to_string())?;
    let nh0_i = nh0 as i32;
    let nh1_i = nh1 as i32;

    {
        let mut launch = stream.launch_builder(&copy_root);
        launch
            .arg(&g_w0)
            .arg(&g_w1)
            .arg(&mut g_reach0)
            .arg(&mut g_reach1)
            .arg(&nh0_i)
            .arg(&nh1_i);
        unsafe { launch.launch(LaunchConfig::for_num_elems(nh0.max(nh1) as u32)) }
            .map_err(|e| format!("copy_root launch: {e}"))?;
    }
    stream.synchronize().map_err(|e| e.to_string())?;

    let r0_out = stream.clone_dtoh(&g_reach0).map_err(|e| e.to_string())?;
    let r1_out = stream.clone_dtoh(&g_reach1).map_err(|e| e.to_string())?;
    if r0_out != w0_host || r1_out != w1_host {
        return Err("copy_root output mismatch".to_string());
    }
    println!("[PASS] real copy_root kernel execution (nh0={nh0}, nh1={nh1})");

    // 6. HIP Graph capture & multi-replay check.
    if graphs_supported {
        stream
            .begin_capture(CaptureMode::ThreadLocal)
            .map_err(|e| format!("begin_capture: {e}"))?;
        stream
            .memset_zeros(&mut g_reach0)
            .map_err(|e| format!("graph memset_zeros r0: {e}"))?;
        stream
            .memset_zeros(&mut g_reach1)
            .map_err(|e| format!("graph memset_zeros r1: {e}"))?;
        {
            let mut launch = stream.launch_builder(&copy_root);
            launch
                .arg(&g_w0)
                .arg(&g_w1)
                .arg(&mut g_reach0)
                .arg(&mut g_reach1)
                .arg(&nh0_i)
                .arg(&nh1_i);
            unsafe { launch.launch(LaunchConfig::for_num_elems(nh0.max(nh1) as u32)) }
                .map_err(|e| format!("graph copy_root: {e}"))?;
        }
        let graph = stream
            .end_capture(GraphInstantiateFlags::AutoFreeOnLaunch)
            .map_err(|e| format!("end_capture: {e}"))?
            .ok_or_else(|| "end_capture returned None".to_string())?;

        // Replay 1 (clear destinations first so pass proves graph ran).
        stream
            .memset_zeros(&mut g_reach0)
            .map_err(|e| e.to_string())?;
        stream
            .memset_zeros(&mut g_reach1)
            .map_err(|e| e.to_string())?;
        graph.launch().map_err(|e| format!("graph replay 1: {e}"))?;
        stream.synchronize().map_err(|e| e.to_string())?;
        if stream.clone_dtoh(&g_reach0).map_err(|e| e.to_string())? != w0_host
            || stream.clone_dtoh(&g_reach1).map_err(|e| e.to_string())? != w1_host
        {
            return Err("HIP graph replay 1 output mismatch".to_string());
        }

        // Replay 2 with updated inputs in same device buffers.
        let w0_alt: Vec<f32> = (0..nh0).map(|i| (i as f32 + 7.0) * 0.5).collect();
        let w1_alt: Vec<f32> = (0..nh1).map(|i| (i as f32 + 9.0) * 0.75).collect();
        stream
            .memcpy_htod(&w0_alt, &mut g_w0)
            .map_err(|e| e.to_string())?;
        stream
            .memcpy_htod(&w1_alt, &mut g_w1)
            .map_err(|e| e.to_string())?;
        stream
            .memset_zeros(&mut g_reach0)
            .map_err(|e| e.to_string())?;
        stream
            .memset_zeros(&mut g_reach1)
            .map_err(|e| e.to_string())?;
        graph.launch().map_err(|e| format!("graph replay 2: {e}"))?;
        stream.synchronize().map_err(|e| e.to_string())?;
        if stream.clone_dtoh(&g_reach0).map_err(|e| e.to_string())? != w0_alt
            || stream.clone_dtoh(&g_reach1).map_err(|e| e.to_string())? != w1_alt
        {
            return Err("HIP graph replay 2 output mismatch".to_string());
        }
        println!("[PASS] HIP graph capture + 2 replays");
    } else {
        println!("[SKIP] HIP graph capture disabled via GTOPEN_HIP_GRAPHS");
    }

    println!("ALL HIP SMOKE CHECKS PASSED");
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("[FAIL] {err}");
            ExitCode::FAILURE
        }
    }
}
