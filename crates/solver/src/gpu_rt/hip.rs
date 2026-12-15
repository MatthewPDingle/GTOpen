//! Dynamic-loading AMD HIP + hipRTC runtime backend.
//!
//! Zero compile-time ROCm/HIP SDK dependency: discovers and loads `amdhip64`
//! and `hiprtc` at runtime via `libloading`, targeting Windows RX 7800 XT
//! (`gfx1101` / RDNA 3) and Linux ROCm.

use std::{
    collections::HashSet,
    ffi::{c_char, c_int, c_uint, c_void, CStr, CString},
    fmt,
    marker::PhantomData,
    ops::RangeBounds,
    path::{Path, PathBuf},
    ptr,
    sync::{Arc, OnceLock},
};

use libloading::Library;

use super::{
    prelude::prepare_hip_source, resolve_range, CaptureMode, DeviceRepr, GraphInstantiateFlags,
    LaunchConfig, ValidAsZeroBits,
};

pub(crate) const HIP_SUCCESS: i32 = 0;
pub(crate) const HIP_ERROR_OUT_OF_MEMORY: i32 = 2;

const HIP_MEMCPY_HOST_TO_DEVICE: i32 = 1;
const HIP_MEMCPY_DEVICE_TO_HOST: i32 = 2;
const HIP_MEMCPY_DEVICE_TO_DEVICE: i32 = 3;

const HIP_FUNC_ATTRIBUTE_SHARED_SIZE_BYTES: i32 = 1;

const HIP_STREAM_CAPTURE_MODE_GLOBAL: i32 = 0;
const HIP_STREAM_CAPTURE_MODE_THREAD_LOCAL: i32 = 1;
const HIP_STREAM_CAPTURE_MODE_RELAXED: i32 = 2;

const RDNA3_MAX_LDS_BYTES: usize = 65_536;

pub(crate) type HipStreamRaw = *mut c_void;
pub(crate) type HipModuleRaw = *mut c_void;
pub(crate) type HipFunctionRaw = *mut c_void;
pub(crate) type HipGraphRaw = *mut c_void;
pub(crate) type HipGraphExecRaw = *mut c_void;
pub(crate) type HipEventRaw = *mut c_void;
pub(crate) type HiprtcProgramRaw = *mut c_void;

#[derive(Clone, Debug)]
pub struct HipError {
    pub code: i32,
    pub message: String,
}

impl HipError {
    pub(crate) fn new(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub(crate) fn is_oom(&self) -> bool {
        self.code == HIP_ERROR_OUT_OF_MEMORY
    }
}

impl fmt::Display for HipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.code == 0 {
            write!(f, "hip: {}", self.message)
        } else {
            write!(f, "hip({}): {}", self.code, self.message)
        }
    }
}

impl std::error::Error for HipError {}

impl From<HipError> for String {
    fn from(err: HipError) -> Self {
        err.to_string()
    }
}

struct HipApi {
    hip_init: unsafe extern "C" fn(c_uint) -> c_int,
    hip_get_device_count: unsafe extern "C" fn(*mut c_int) -> c_int,
    hip_set_device: unsafe extern "C" fn(c_int) -> c_int,
    hip_device_get: unsafe extern "C" fn(*mut c_int, c_int) -> c_int,
    hip_device_get_name: unsafe extern "C" fn(*mut c_char, c_int, c_int) -> c_int,
    hip_device_compute_capability: unsafe extern "C" fn(*mut c_int, *mut c_int, c_int) -> c_int,
    hip_mem_get_info: unsafe extern "C" fn(*mut usize, *mut usize) -> c_int,
    hip_malloc: unsafe extern "C" fn(*mut *mut c_void, usize) -> c_int,
    hip_free: unsafe extern "C" fn(*mut c_void) -> c_int,
    hip_host_malloc: unsafe extern "C" fn(*mut *mut c_void, usize, c_uint) -> c_int,
    hip_host_free: unsafe extern "C" fn(*mut c_void) -> c_int,
    hip_memcpy_async:
        unsafe extern "C" fn(*mut c_void, *const c_void, usize, c_int, HipStreamRaw) -> c_int,
    hip_memset_async: unsafe extern "C" fn(*mut c_void, c_int, usize, HipStreamRaw) -> c_int,
    hip_stream_create: unsafe extern "C" fn(*mut HipStreamRaw) -> c_int,
    hip_stream_destroy: unsafe extern "C" fn(HipStreamRaw) -> c_int,
    hip_stream_synchronize: unsafe extern "C" fn(HipStreamRaw) -> c_int,
    hip_module_load_data: unsafe extern "C" fn(*mut HipModuleRaw, *const c_void) -> c_int,
    hip_module_unload: unsafe extern "C" fn(HipModuleRaw) -> c_int,
    hip_module_get_function:
        unsafe extern "C" fn(*mut HipFunctionRaw, HipModuleRaw, *const c_char) -> c_int,
    hip_module_launch_kernel: unsafe extern "C" fn(
        HipFunctionRaw,
        c_uint,
        c_uint,
        c_uint,
        c_uint,
        c_uint,
        c_uint,
        c_uint,
        HipStreamRaw,
        *mut *mut c_void,
        *mut *mut c_void,
    ) -> c_int,
    hip_func_get_attribute: Option<unsafe extern "C" fn(*mut c_int, c_int, HipFunctionRaw) -> c_int>,
    hip_stream_begin_capture: unsafe extern "C" fn(HipStreamRaw, c_int) -> c_int,
    hip_stream_end_capture: unsafe extern "C" fn(HipStreamRaw, *mut HipGraphRaw) -> c_int,
    hip_graph_instantiate: unsafe extern "C" fn(
        *mut HipGraphExecRaw,
        HipGraphRaw,
        *mut *mut c_void,
        *mut c_char,
        usize,
    ) -> c_int,
    hip_graph_launch: unsafe extern "C" fn(HipGraphExecRaw, HipStreamRaw) -> c_int,
    hip_graph_exec_destroy: unsafe extern "C" fn(HipGraphExecRaw) -> c_int,
    hip_graph_destroy: unsafe extern "C" fn(HipGraphRaw) -> c_int,
    hip_event_create: unsafe extern "C" fn(*mut HipEventRaw) -> c_int,
    hip_event_destroy: unsafe extern "C" fn(HipEventRaw) -> c_int,
    hip_event_record: unsafe extern "C" fn(HipEventRaw, HipStreamRaw) -> c_int,
    hip_event_elapsed_time: unsafe extern "C" fn(*mut f32, HipEventRaw, HipEventRaw) -> c_int,
    hip_get_error_name: Option<unsafe extern "C" fn(c_int) -> *const c_char>,
    hip_get_error_string: Option<unsafe extern "C" fn(c_int) -> *const c_char>,

    hiprtc_create_program: unsafe extern "C" fn(
        *mut HiprtcProgramRaw,
        *const c_char,
        *const c_char,
        c_int,
        *const *const c_char,
        *const *const c_char,
    ) -> c_int,
    hiprtc_compile_program:
        unsafe extern "C" fn(HiprtcProgramRaw, c_int, *const *const c_char) -> c_int,
    hiprtc_get_code_size: unsafe extern "C" fn(HiprtcProgramRaw, *mut usize) -> c_int,
    hiprtc_get_code: unsafe extern "C" fn(HiprtcProgramRaw, *mut c_char) -> c_int,
    hiprtc_get_program_log_size: unsafe extern "C" fn(HiprtcProgramRaw, *mut usize) -> c_int,
    hiprtc_get_program_log: unsafe extern "C" fn(HiprtcProgramRaw, *mut c_char) -> c_int,
    hiprtc_destroy_program: unsafe extern "C" fn(*mut HiprtcProgramRaw) -> c_int,
    hiprtc_get_error_string: Option<unsafe extern "C" fn(c_int) -> *const c_char>,
}

struct HipRuntime {
    _hip_lib: Library,
    _rtc_lib: Library,
    hip_lib_path: String,
    rtc_lib_path: String,
    api: HipApi,
}

impl fmt::Debug for HipRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HipRuntime")
            .field("hip_lib_path", &self.hip_lib_path)
            .field("rtc_lib_path", &self.rtc_lib_path)
            .finish()
    }
}

unsafe impl Send for HipRuntime {}
unsafe impl Sync for HipRuntime {}

static HIP_RUNTIME: OnceLock<Result<HipRuntime, String>> = OnceLock::new();

#[derive(Clone, Debug, Default)]
pub(crate) struct HipEnv {
    pub gtopen_hip_dir: Option<String>,
    pub hip_path: Option<String>,
    pub rocm_path: Option<String>,
    pub rocm_home: Option<String>,
}

impl HipEnv {
    fn from_process() -> Self {
        let non_empty = |k: &str| {
            std::env::var(k)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };
        Self {
            gtopen_hip_dir: non_empty("GTOPEN_HIP_DIR"),
            hip_path: non_empty("HIP_PATH"),
            rocm_path: non_empty("ROCM_PATH"),
            rocm_home: non_empty("ROCM_HOME"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct HipCandidatePlan {
    /// Directories that contain both an `amdhip64` binary and a `hiprtc` binary,
    /// ordered from highest-priority directory to lowest.
    pub paired: Vec<(PathBuf, PathBuf)>,
    /// Standalone `amdhip64` candidates from searched directories.
    pub hip_candidates: Vec<PathBuf>,
    /// Standalone `hiprtc` candidates from searched directories.
    pub rtc_candidates: Vec<PathBuf>,
    /// Bare OS loader names tried last (`PATH` / `System32` / `ld.so`).
    pub hip_bare_names: Vec<&'static str>,
    pub rtc_bare_names: Vec<&'static str>,
}

fn parse_numeric_version(name: &str) -> Vec<u64> {
    let mut parts = Vec::new();
    let mut cur: Option<u64> = None;
    for b in name.bytes() {
        if b.is_ascii_digit() {
            let d = (b - b'0') as u64;
            cur = Some(cur.unwrap_or(0).saturating_mul(10).saturating_add(d));
        } else if let Some(v) = cur.take() {
            parts.push(v);
        }
    }
    if let Some(v) = cur {
        parts.push(v);
    }
    parts
}

fn compare_version_desc(a: &str, b: &str) -> std::cmp::Ordering {
    let va = parse_numeric_version(a);
    let vb = parse_numeric_version(b);
    let max_len = va.len().max(vb.len());
    for i in 0..max_len {
        let da = va.get(i).copied().unwrap_or(0);
        let db = vb.get(i).copied().unwrap_or(0);
        match db.cmp(&da) {
            std::cmp::Ordering::Equal => continue,
            ord => return ord,
        }
    }
    b.cmp(a)
}

pub(crate) fn rank_amdhip_filename(name: &str, is_windows: bool) -> Option<(u8, u64)> {
    let lower = name.to_ascii_lowercase();
    if is_windows {
        if !lower.starts_with("amdhip64") || !lower.ends_with(".dll") {
            return None;
        }
        let stem = &lower[..lower.len() - 4];
        if stem == "amdhip64" {
            return Some((0, 1));
        }
        let suffix = stem.strip_prefix("amdhip64")?;
        let digits = suffix.strip_prefix('_').unwrap_or(suffix);
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            return Some((1, digits.parse::<u64>().unwrap_or(0)));
        }
        Some((0, 0))
    } else {
        if lower == "libamdhip64.so" {
            return Some((2, 0));
        }
        let rest = lower.strip_prefix("libamdhip64.so.")?;
        let major_str = rest.split('.').next().unwrap_or("");
        if !major_str.is_empty() && major_str.bytes().all(|b| b.is_ascii_digit()) {
            return Some((1, major_str.parse::<u64>().unwrap_or(0)));
        }
        Some((0, 0))
    }
}

pub(crate) fn rank_hiprtc_filename(name: &str, is_windows: bool) -> Option<(u8, u64, u64)> {
    let lower = name.to_ascii_lowercase();
    if lower.contains("builtins") {
        return None;
    }
    if is_windows {
        if !lower.starts_with("hiprtc") || !lower.ends_with(".dll") {
            return None;
        }
        let stem = &lower[..lower.len() - 4];
        if stem == "hiprtc" {
            return Some((0, 1, 0));
        }
        let suffix = stem.strip_prefix("hiprtc")?;
        let digits = suffix.strip_prefix('_').unwrap_or(suffix);
        if digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_digit()) {
            let maj = digits[..2].parse::<u64>().unwrap_or(0);
            let min = digits[2..].parse::<u64>().unwrap_or(0);
            return Some((2, maj, min));
        }
        if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) {
            return Some((1, digits.parse::<u64>().unwrap_or(0), 0));
        }
        Some((0, 0, 0))
    } else {
        if lower == "libhiprtc.so" {
            return Some((2, 0, 0));
        }
        let rest = lower.strip_prefix("libhiprtc.so.")?;
        let mut iter = rest.split('.');
        let maj = iter
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        let min = iter
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        Some((1, maj, min))
    }
}

fn push_unique_dir(dirs: &mut Vec<PathBuf>, seen: &mut HashSet<PathBuf>, dir: PathBuf) {
    if dir.as_os_str().is_empty() {
        return;
    }
    let key = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
    if seen.insert(key) {
        dirs.push(dir);
    }
}

fn scan_dir_ranked<R: Ord>(
    dir: &Path,
    rank_fn: impl Fn(&str) -> Option<R>,
) -> Vec<(R, String, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut matches = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some(rank) = rank_fn(name) {
            matches.push((rank, name.to_string(), path));
        }
    }
    matches.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    matches
}

pub(crate) fn discover_hip_candidates_with(
    env: &HipEnv,
    cwd: Option<&Path>,
    exe_dir: Option<&Path>,
    os_roots: &[&Path],
    is_windows: bool,
) -> HipCandidatePlan {
    let mut dirs = Vec::new();
    let mut seen = HashSet::new();

    if let Some(dir) = env.gtopen_hip_dir.as_deref() {
        let p = PathBuf::from(dir);
        push_unique_dir(&mut dirs, &mut seen, p.join("bin"));
        push_unique_dir(&mut dirs, &mut seen, p.join("lib"));
        push_unique_dir(&mut dirs, &mut seen, p);
    }

    for base in [cwd, exe_dir].into_iter().flatten() {
        let bundle = base.join(".rocm-hip");
        push_unique_dir(&mut dirs, &mut seen, bundle.join("bin"));
        push_unique_dir(&mut dirs, &mut seen, bundle.join("lib"));
        push_unique_dir(&mut dirs, &mut seen, bundle);
    }

    if let Some(hip_path) = env.hip_path.as_deref() {
        let p = PathBuf::from(hip_path);
        push_unique_dir(&mut dirs, &mut seen, p.join("bin"));
        push_unique_dir(&mut dirs, &mut seen, p);
    }

    for rocm_dir in [env.rocm_path.as_deref(), env.rocm_home.as_deref()]
        .into_iter()
        .flatten()
    {
        let p = PathBuf::from(rocm_dir);
        push_unique_dir(&mut dirs, &mut seen, p.join("bin"));
        push_unique_dir(&mut dirs, &mut seen, p.join("lib"));
        push_unique_dir(&mut dirs, &mut seen, p.join("lib64"));
        push_unique_dir(&mut dirs, &mut seen, p);
    }

    if is_windows {
        for root in os_roots {
            if let Ok(entries) = std::fs::read_dir(root) {
                let mut subdirs: Vec<(String, PathBuf)> = entries
                    .flatten()
                    .filter_map(|e| {
                        let p = e.path();
                        if !p.is_dir() {
                            return None;
                        }
                        let name = p.file_name()?.to_str()?.to_string();
                        Some((name, p))
                    })
                    .collect();
                subdirs.sort_by(|a, b| compare_version_desc(&a.0, &b.0));
                for (_, sub) in subdirs {
                    push_unique_dir(&mut dirs, &mut seen, sub.join("bin"));
                    push_unique_dir(&mut dirs, &mut seen, sub);
                }
            }
            push_unique_dir(&mut dirs, &mut seen, root.join("bin"));
        }
    } else {
        for root in os_roots {
            push_unique_dir(&mut dirs, &mut seen, root.to_path_buf());
        }
        if let Ok(entries) = std::fs::read_dir("/opt") {
            let mut rocm_vers: Vec<(String, PathBuf)> = entries
                .flatten()
                .filter_map(|e| {
                    let p = e.path();
                    if !p.is_dir() {
                        return None;
                    }
                    let name = p.file_name()?.to_str()?.to_string();
                    if name.starts_with("rocm-") {
                        Some((name, p))
                    } else {
                        None
                    }
                })
                .collect();
            rocm_vers.sort_by(|a, b| compare_version_desc(&a.0, &b.0));
            for (_, sub) in rocm_vers {
                push_unique_dir(&mut dirs, &mut seen, sub.join("lib"));
                push_unique_dir(&mut dirs, &mut seen, sub.join("lib64"));
            }
        }
    }

    let mut paired = Vec::new();
    let mut hip_candidates = Vec::new();
    let mut rtc_candidates = Vec::new();

    for dir in &dirs {
        let hips = scan_dir_ranked(dir, |name| rank_amdhip_filename(name, is_windows));
        let rtcs = scan_dir_ranked(dir, |name| rank_hiprtc_filename(name, is_windows));
        if let (Some(h), Some(r)) = (hips.first(), rtcs.first()) {
            paired.push((h.2.clone(), r.2.clone()));
        }
        for (_, _, p) in hips {
            hip_candidates.push(p);
        }
        for (_, _, p) in rtcs {
            rtc_candidates.push(p);
        }
    }

    let (hip_bare_names, rtc_bare_names) = if is_windows {
        (
            vec!["amdhip64_7.dll", "amdhip64_6.dll", "amdhip64.dll"],
            vec![
                "hiprtc0702.dll",
                "hiprtc0701.dll",
                "hiprtc0700.dll",
                "hiprtc0604.dll",
                "hiprtc0603.dll",
                "hiprtc0602.dll",
                "hiprtc0601.dll",
                "hiprtc0600.dll",
                "hiprtc0507.dll",
                "hiprtc.dll",
            ],
        )
    } else {
        (
            vec!["libamdhip64.so", "libamdhip64.so.7", "libamdhip64.so.6"],
            vec!["libhiprtc.so", "libhiprtc.so.7", "libhiprtc.so.6"],
        )
    };

    HipCandidatePlan {
        paired,
        hip_candidates,
        rtc_candidates,
        hip_bare_names,
        rtc_bare_names,
    }
}

fn discover_hip_candidates() -> HipCandidatePlan {
    let env = HipEnv::from_process();
    let cwd = std::env::current_dir().ok();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    #[cfg(target_os = "windows")]
    let (roots, is_windows) = (
        [
            Path::new(r"C:\Program Files\AMD\ROCm"),
            Path::new(r"C:\AMD\ROCm"),
        ],
        true,
    );
    #[cfg(not(target_os = "windows"))]
    let (roots, is_windows) = (
        [
            Path::new("/opt/rocm/lib"),
            Path::new("/opt/rocm/lib64"),
            Path::new("/usr/lib/x86_64-linux-gnu"),
            Path::new("/usr/lib64"),
        ],
        false,
    );
    discover_hip_candidates_with(
        &env,
        cwd.as_deref(),
        exe_dir.as_deref(),
        &roots,
        is_windows,
    )
}

unsafe fn open_library_path(path: &Path) -> Result<Library, String> {
    #[cfg(target_os = "windows")]
    {
        if path.parent().is_some_and(|p| !p.as_os_str().is_empty()) {
            use libloading::os::windows::{
                Library as WinLib, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_WITH_ALTERED_SEARCH_PATH,
            };
            let primary = unsafe {
                WinLib::load_with_flags(
                    path,
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
                )
            };
            match primary {
                Ok(lib) => return Ok(Library::from(lib)),
                Err(first_err) => {
                    let fallback =
                        unsafe { WinLib::load_with_flags(path, LOAD_WITH_ALTERED_SEARCH_PATH) };
                    return match fallback {
                        Ok(lib) => Ok(Library::from(lib)),
                        Err(second_err) => Err(format!(
                            "{} ({first_err}; fallback: {second_err})",
                            path.display()
                        )),
                    };
                }
            }
        }
    }
    unsafe { Library::new(path) }.map_err(|err| format!("{} ({err})", path.display()))
}

unsafe fn get_sym<T: Copy>(lib: &Library, name: &[u8], lib_label: &str) -> Result<T, String> {
    let sym = unsafe { lib.get::<T>(name) }.map_err(|err| {
        let s = std::str::from_utf8(name)
            .unwrap_or("?")
            .trim_end_matches('\0');
        format!("missing symbol `{s}` in {lib_label}: {err}")
    })?;
    Ok(*sym)
}

unsafe fn get_opt_sym<T: Copy>(lib: &Library, name: &[u8]) -> Option<T> {
    unsafe { lib.get::<T>(name) }.ok().map(|s| *s)
}

fn load_hip_runtime() -> Result<&'static HipRuntime, String> {
    let res = HIP_RUNTIME.get_or_init(|| {
        let plan = discover_hip_candidates();
        let mut attempts = Vec::new();
        let mut loaded_pair: Option<(Library, Library, String, String)> = None;

        // 1. Always prefer a paired SDK folder where amdhip64 and hiprtc live together.
        for (hip_path, rtc_path) in &plan.paired {
            match (unsafe { open_library_path(hip_path) }, unsafe {
                open_library_path(rtc_path)
            }) {
                (Ok(h), Ok(r)) => {
                    loaded_pair = Some((
                        h,
                        r,
                        hip_path.display().to_string(),
                        rtc_path.display().to_string(),
                    ));
                    break;
                }
                (Err(e), _) => attempts.push(format!("hip={e}")),
                (Ok(_), Err(e)) => attempts.push(format!("rtc={e}")),
            }
        }

        // 2. Fallback: load best amdhip64 and best hiprtc independently.
        let (hip_lib, rtc_lib, hip_lib_path, rtc_lib_path) = if let Some(pair) = loaded_pair {
            pair
        } else {
            let mut hip_loaded: Option<(Library, String)> = None;
            for path in plan
                .hip_candidates
                .iter()
                .cloned()
                .chain(plan.hip_bare_names.iter().map(PathBuf::from))
            {
                match unsafe { open_library_path(&path) } {
                    Ok(lib) => {
                        hip_loaded = Some((lib, path.display().to_string()));
                        break;
                    }
                    Err(e) => attempts.push(format!("hip={e}")),
                }
            }
            let Some((hip_lib, hip_lib_path)) = hip_loaded else {
                let tried = if attempts.is_empty() {
                    plan.hip_bare_names.join(", ")
                } else {
                    attempts.join("; ")
                };
                return Err(format!(
                    "AMD HIP runtime (amdhip64) not found or failed to load (tried: {tried})"
                ));
            };

            let mut rtc_loaded: Option<(Library, String)> = None;
            let mut rtc_attempts = Vec::new();
            for path in plan
                .rtc_candidates
                .iter()
                .cloned()
                .chain(plan.rtc_bare_names.iter().map(PathBuf::from))
            {
                match unsafe { open_library_path(&path) } {
                    Ok(lib) => {
                        rtc_loaded = Some((lib, path.display().to_string()));
                        break;
                    }
                    Err(e) => rtc_attempts.push(e),
                }
            }
            let Some((rtc_lib, rtc_lib_path)) = rtc_loaded else {
                return Err(format!(
                    "loaded HIP runtime ({hip_lib_path}), but could not find hiprtc (tried: {}). \
                     On Windows, install the AMD HIP SDK (ROCm) or set GTOPEN_HIP_DIR to its bin\\ folder.",
                    rtc_attempts.join("; ")
                ));
            };
            (hip_lib, rtc_lib, hip_lib_path, rtc_lib_path)
        };

        let api = unsafe {
            HipApi {
                hip_init: get_sym(&hip_lib, b"hipInit\0", &hip_lib_path)?,
                hip_get_device_count: get_sym(&hip_lib, b"hipGetDeviceCount\0", &hip_lib_path)?,
                hip_set_device: get_sym(&hip_lib, b"hipSetDevice\0", &hip_lib_path)?,
                hip_device_get: get_sym(&hip_lib, b"hipDeviceGet\0", &hip_lib_path)?,
                hip_device_get_name: get_sym(&hip_lib, b"hipDeviceGetName\0", &hip_lib_path)?,
                hip_device_compute_capability: get_sym(
                    &hip_lib,
                    b"hipDeviceComputeCapability\0",
                    &hip_lib_path,
                )?,
                hip_mem_get_info: get_sym(&hip_lib, b"hipMemGetInfo\0", &hip_lib_path)?,
                hip_malloc: get_sym(&hip_lib, b"hipMalloc\0", &hip_lib_path)?,
                hip_free: get_sym(&hip_lib, b"hipFree\0", &hip_lib_path)?,
                hip_host_malloc: get_sym(&hip_lib, b"hipHostMalloc\0", &hip_lib_path)?,
                hip_host_free: get_sym(&hip_lib, b"hipHostFree\0", &hip_lib_path)?,
                hip_memcpy_async: get_sym(&hip_lib, b"hipMemcpyAsync\0", &hip_lib_path)?,
                hip_memset_async: get_sym(&hip_lib, b"hipMemsetAsync\0", &hip_lib_path)?,
                hip_stream_create: get_sym(&hip_lib, b"hipStreamCreate\0", &hip_lib_path)?,
                hip_stream_destroy: get_sym(&hip_lib, b"hipStreamDestroy\0", &hip_lib_path)?,
                hip_stream_synchronize: get_sym(
                    &hip_lib,
                    b"hipStreamSynchronize\0",
                    &hip_lib_path,
                )?,
                hip_module_load_data: get_sym(&hip_lib, b"hipModuleLoadData\0", &hip_lib_path)?,
                hip_module_unload: get_sym(&hip_lib, b"hipModuleUnload\0", &hip_lib_path)?,
                hip_module_get_function: get_sym(
                    &hip_lib,
                    b"hipModuleGetFunction\0",
                    &hip_lib_path,
                )?,
                hip_module_launch_kernel: get_sym(
                    &hip_lib,
                    b"hipModuleLaunchKernel\0",
                    &hip_lib_path,
                )?,
                hip_func_get_attribute: get_opt_sym(&hip_lib, b"hipFuncGetAttribute\0"),
                hip_stream_begin_capture: get_sym(
                    &hip_lib,
                    b"hipStreamBeginCapture\0",
                    &hip_lib_path,
                )?,
                hip_stream_end_capture: get_sym(
                    &hip_lib,
                    b"hipStreamEndCapture\0",
                    &hip_lib_path,
                )?,
                hip_graph_instantiate: get_sym(
                    &hip_lib,
                    b"hipGraphInstantiate\0",
                    &hip_lib_path,
                )?,
                hip_graph_launch: get_sym(&hip_lib, b"hipGraphLaunch\0", &hip_lib_path)?,
                hip_graph_exec_destroy: get_sym(
                    &hip_lib,
                    b"hipGraphExecDestroy\0",
                    &hip_lib_path,
                )?,
                hip_graph_destroy: get_sym(&hip_lib, b"hipGraphDestroy\0", &hip_lib_path)?,
                hip_event_create: get_sym(&hip_lib, b"hipEventCreate\0", &hip_lib_path)?,
                hip_event_destroy: get_sym(&hip_lib, b"hipEventDestroy\0", &hip_lib_path)?,
                hip_event_record: get_sym(&hip_lib, b"hipEventRecord\0", &hip_lib_path)?,
                hip_event_elapsed_time: get_sym(
                    &hip_lib,
                    b"hipEventElapsedTime\0",
                    &hip_lib_path,
                )?,
                hip_get_error_name: get_opt_sym(&hip_lib, b"hipGetErrorName\0"),
                hip_get_error_string: get_opt_sym(&hip_lib, b"hipGetErrorString\0"),

                hiprtc_create_program: get_sym(
                    &rtc_lib,
                    b"hiprtcCreateProgram\0",
                    &rtc_lib_path,
                )?,
                hiprtc_compile_program: get_sym(
                    &rtc_lib,
                    b"hiprtcCompileProgram\0",
                    &rtc_lib_path,
                )?,
                hiprtc_get_code_size: get_sym(
                    &rtc_lib,
                    b"hiprtcGetCodeSize\0",
                    &rtc_lib_path,
                )?,
                hiprtc_get_code: get_sym(&rtc_lib, b"hiprtcGetCode\0", &rtc_lib_path)?,
                hiprtc_get_program_log_size: get_sym(
                    &rtc_lib,
                    b"hiprtcGetProgramLogSize\0",
                    &rtc_lib_path,
                )?,
                hiprtc_get_program_log: get_sym(
                    &rtc_lib,
                    b"hiprtcGetProgramLog\0",
                    &rtc_lib_path,
                )?,
                hiprtc_destroy_program: get_sym(
                    &rtc_lib,
                    b"hiprtcDestroyProgram\0",
                    &rtc_lib_path,
                )?,
                hiprtc_get_error_string: get_opt_sym(&rtc_lib, b"hiprtcGetErrorString\0"),
            }
        };

        Ok(HipRuntime {
            _hip_lib: hip_lib,
            _rtc_lib: rtc_lib,
            hip_lib_path,
            rtc_lib_path,
            api,
        })
    });
    res.as_ref().map_err(Clone::clone)
}

fn hip_check(rt: &HipRuntime, code: i32, op: &str) -> Result<(), HipError> {
    if code == HIP_SUCCESS {
        return Ok(());
    }
    let name = rt
        .api
        .hip_get_error_name
        .and_then(|f| {
            let p = unsafe { f(code) };
            (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| format!("code {code}"));
    let desc = rt
        .api
        .hip_get_error_string
        .and_then(|f| {
            let p = unsafe { f(code) };
            (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    let msg = if desc.is_empty() {
        format!("{op}: {name}")
    } else {
        format!("{op}: {name} ({desc})")
    };
    Err(HipError::new(code, msg))
}

fn rtc_err_string(rt: &HipRuntime, code: i32) -> String {
    rt.api
        .hiprtc_get_error_string
        .and_then(|f| {
            let p = unsafe { f(code) };
            (!p.is_null()).then(|| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| format!("hiprtc code {code}"))
}

#[derive(Debug)]
pub struct HipContext {
    rt: &'static HipRuntime,
    device_id: i32,
}

unsafe impl Send for HipContext {}
unsafe impl Sync for HipContext {}

impl PartialEq for HipContext {
    fn eq(&self, other: &Self) -> bool {
        self.device_id == other.device_id
    }
}

impl Eq for HipContext {}

impl HipContext {
    pub fn new(ordinal: usize) -> Result<Arc<Self>, HipError> {
        let rt = load_hip_runtime().map_err(|m| HipError::new(0, m))?;
        let rc = unsafe { (rt.api.hip_init)(0) };
        hip_check(rt, rc, "hipInit")?;
        let mut count: c_int = 0;
        let rc = unsafe { (rt.api.hip_get_device_count)(&mut count) };
        hip_check(rt, rc, "hipGetDeviceCount")?;
        if count <= 0 || ordinal >= count as usize {
            return Err(HipError::new(
                0,
                format!("HIP device ordinal {ordinal} out of range (found {count} devices)"),
            ));
        }
        let mut dev: c_int = 0;
        let rc = unsafe { (rt.api.hip_device_get)(&mut dev, ordinal as c_int) };
        hip_check(rt, rc, "hipDeviceGet")?;
        let rc = unsafe { (rt.api.hip_set_device)(dev) };
        hip_check(rt, rc, "hipSetDevice")?;
        Ok(Arc::new(Self { rt, device_id: dev }))
    }

    pub fn bind_to_thread(&self) -> Result<(), HipError> {
        let rc = unsafe { (self.rt.api.hip_set_device)(self.device_id) };
        hip_check(self.rt, rc, "hipSetDevice")
    }

    pub fn device_name(&self) -> Result<String, HipError> {
        self.bind_to_thread()?;
        let mut buf = [0u8; 256];
        let rc = unsafe {
            (self.rt.api.hip_device_get_name)(
                buf.as_mut_ptr() as *mut c_char,
                buf.len() as c_int,
                self.device_id,
            )
        };
        hip_check(self.rt, rc, "hipDeviceGetName")?;
        let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Ok(String::from_utf8_lossy(&buf[..nul]).trim().to_string())
    }

    pub fn compute_capability(&self) -> Result<(i32, i32), HipError> {
        self.bind_to_thread()?;
        let mut major: c_int = 0;
        let mut minor: c_int = 0;
        let rc = unsafe {
            (self.rt.api.hip_device_compute_capability)(&mut major, &mut minor, self.device_id)
        };
        hip_check(self.rt, rc, "hipDeviceComputeCapability")?;
        Ok((major, minor))
    }

    pub fn mem_get_info(&self) -> Result<(usize, usize), HipError> {
        self.bind_to_thread()?;
        let mut free = 0usize;
        let mut total = 0usize;
        let rc = unsafe { (self.rt.api.hip_mem_get_info)(&mut free, &mut total) };
        hip_check(self.rt, rc, "hipMemGetInfo")?;
        Ok((free, total))
    }

    pub fn loaded_libraries(&self) -> (&'static str, &'static str) {
        (&self.rt.hip_lib_path, &self.rt.rtc_lib_path)
    }

    pub fn supports_graphs(&self) -> bool {
        !matches!(
            std::env::var("GTOPEN_HIP_GRAPHS")
                .ok()
                .map(|v| v.trim().to_ascii_lowercase())
                .as_deref(),
            Some("0" | "false" | "off")
        )
    }

    pub fn new_stream(self: &Arc<Self>) -> Result<Arc<HipStream>, HipError> {
        self.bind_to_thread()?;
        let mut raw: HipStreamRaw = ptr::null_mut();
        let rc = unsafe { (self.rt.api.hip_stream_create)(&mut raw) };
        hip_check(self.rt, rc, "hipStreamCreate")?;
        Ok(Arc::new(HipStream {
            raw,
            ctx: self.clone(),
        }))
    }

    pub fn new_event(self: &Arc<Self>) -> Result<HipEvent, HipError> {
        self.bind_to_thread()?;
        let mut raw: HipEventRaw = ptr::null_mut();
        let rc = unsafe { (self.rt.api.hip_event_create)(&mut raw) };
        hip_check(self.rt, rc, "hipEventCreate")?;
        Ok(HipEvent {
            raw,
            ctx: self.clone(),
        })
    }

    pub fn compile_kernel(&self, name: &str, source: &str) -> Result<Vec<u8>, HipError> {
        self.bind_to_thread()?;
        let prepared = prepare_hip_source(source);
        let c_src = CString::new(prepared)
            .map_err(|_| HipError::new(0, "hiprtc kernel source contains interior NUL byte"))?;
        let c_name = CString::new(name)
            .map_err(|_| HipError::new(0, "hiprtc program name contains interior NUL byte"))?;

        struct ProgGuard {
            rt: &'static HipRuntime,
            prog: HiprtcProgramRaw,
        }
        impl Drop for ProgGuard {
            fn drop(&mut self) {
                if !self.prog.is_null() {
                    unsafe {
                        let _ = (self.rt.api.hiprtc_destroy_program)(&mut self.prog);
                    }
                }
            }
        }

        let mut guard = ProgGuard {
            rt: self.rt,
            prog: ptr::null_mut(),
        };
        let rc = unsafe {
            (self.rt.api.hiprtc_create_program)(
                &mut guard.prog,
                c_src.as_ptr(),
                c_name.as_ptr(),
                0,
                ptr::null(),
                ptr::null(),
            )
        };
        if rc != 0 {
            return Err(HipError::new(
                rc,
                format!("hiprtcCreateProgram({name}): {}", rtc_err_string(self.rt, rc)),
            ));
        }

        let mut opts: Vec<CString> = vec![CString::new("-O3").unwrap()];
        if let Ok(arch) = std::env::var("GTOPEN_HIP_ARCH") {
            let arch = arch.trim();
            if !arch.is_empty() {
                if let Ok(s) = CString::new(format!("--offload-arch={arch}")) {
                    opts.push(s);
                }
            }
        }
        if let Ok(inc) = std::env::var("GTOPEN_HIP_INCLUDE") {
            let inc = inc.trim();
            if !inc.is_empty() {
                if let Ok(s) = CString::new(format!("-I{inc}")) {
                    opts.push(s);
                }
            }
        }
        if let Ok(extra) = std::env::var("GTOPEN_HIP_EXTRA_FLAGS") {
            for tok in extra.split_whitespace() {
                if let Ok(s) = CString::new(tok) {
                    opts.push(s);
                }
            }
        }
        let opt_ptrs: Vec<*const c_char> = opts.iter().map(|s| s.as_ptr()).collect();
        let rc = unsafe {
            (self.rt.api.hiprtc_compile_program)(
                guard.prog,
                opt_ptrs.len() as c_int,
                opt_ptrs.as_ptr(),
            )
        };
        if rc != 0 {
            let mut log_size: usize = 0;
            let log = if unsafe {
                (self.rt.api.hiprtc_get_program_log_size)(guard.prog, &mut log_size)
            } == 0
                && log_size > 0
            {
                let mut buf = vec![0u8; log_size];
                if unsafe {
                    (self.rt.api.hiprtc_get_program_log)(
                        guard.prog,
                        buf.as_mut_ptr() as *mut c_char,
                    )
                } == 0
                {
                    let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                    String::from_utf8_lossy(&buf[..nul]).trim().to_string()
                } else {
                    String::new()
                }
            } else {
                String::new()
            };
            let err_s = rtc_err_string(self.rt, rc);
            let msg = if log.is_empty() {
                format!("hiprtcCompileProgram({name}): {err_s}")
            } else {
                format!("hiprtcCompileProgram({name}): {err_s}\n{log}")
            };
            return Err(HipError::new(rc, msg));
        }

        let mut code_size: usize = 0;
        let rc = unsafe { (self.rt.api.hiprtc_get_code_size)(guard.prog, &mut code_size) };
        if rc != 0 {
            return Err(HipError::new(
                rc,
                format!("hiprtcGetCodeSize({name}): {}", rtc_err_string(self.rt, rc)),
            ));
        }
        let mut code = vec![0u8; code_size];
        if code_size > 0 {
            let rc = unsafe {
                (self.rt.api.hiprtc_get_code)(guard.prog, code.as_mut_ptr() as *mut c_char)
            };
            if rc != 0 {
                return Err(HipError::new(
                    rc,
                    format!("hiprtcGetCode({name}): {}", rtc_err_string(self.rt, rc)),
                ));
            }
        }
        Ok(code)
    }

    pub fn load_module(self: &Arc<Self>, code: &[u8]) -> Result<Arc<HipModule>, HipError> {
        self.bind_to_thread()?;
        if code.is_empty() {
            return Err(HipError::new(0, "hipModuleLoadData: empty HSACO image"));
        }
        // HIP requires the raw ELF code object buffer to be at least 8-byte aligned.
        let aligned: Vec<u64>;
        let ptr = if (code.as_ptr() as usize) % 8 == 0 {
            code.as_ptr() as *const c_void
        } else {
            let words = code.len().div_ceil(8);
            let mut tmp = vec![0u64; words];
            unsafe {
                ptr::copy_nonoverlapping(code.as_ptr(), tmp.as_mut_ptr() as *mut u8, code.len());
            }
            aligned = tmp;
            aligned.as_ptr() as *const c_void
        };
        let mut raw: HipModuleRaw = ptr::null_mut();
        let rc = unsafe { (self.rt.api.hip_module_load_data)(&mut raw, ptr) };
        hip_check(self.rt, rc, "hipModuleLoadData")?;
        Ok(Arc::new(HipModule {
            raw,
            ctx: self.clone(),
        }))
    }
}

#[derive(Debug)]
pub struct HipStream {
    raw: HipStreamRaw,
    ctx: Arc<HipContext>,
}

unsafe impl Send for HipStream {}
unsafe impl Sync for HipStream {}

impl Drop for HipStream {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            let _ = self.ctx.bind_to_thread();
            unsafe {
                let _ = (self.ctx.rt.api.hip_stream_destroy)(self.raw);
            }
            self.raw = ptr::null_mut();
        }
    }
}

impl HipStream {
    pub fn synchronize(&self) -> Result<(), HipError> {
        self.ctx.bind_to_thread()?;
        let rc = unsafe { (self.ctx.rt.api.hip_stream_synchronize)(self.raw) };
        hip_check(self.ctx.rt, rc, "hipStreamSynchronize")
    }

    pub fn null<T>(self: &Arc<Self>) -> Result<HipSlice<T>, HipError> {
        Ok(HipSlice {
            ptr: 0,
            len: 0,
            owned: false,
            stream: self.clone(),
            _marker: PhantomData,
        })
    }

    pub fn alloc_zeros<T: DeviceRepr + ValidAsZeroBits>(
        self: &Arc<Self>,
        len: usize,
    ) -> Result<HipSlice<T>, HipError> {
        self.ctx.bind_to_thread()?;
        let alloc_bytes = len.checked_mul(std::mem::size_of::<T>()).ok_or_else(|| {
            HipError::new(0, "hipMalloc: byte length overflow")
        })?;
        // Empty slices still receive a non-null 4-byte placeholder to mirror cudarc.
        let bytes = alloc_bytes.max(4);
        let mut raw_ptr: *mut c_void = ptr::null_mut();
        let rc = unsafe { (self.ctx.rt.api.hip_malloc)(&mut raw_ptr, bytes) };
        hip_check(self.ctx.rt, rc, "hipMalloc")?;
        let rc = unsafe { (self.ctx.rt.api.hip_memset_async)(raw_ptr, 0, bytes, self.raw) };
        if rc != HIP_SUCCESS {
            unsafe {
                let _ = (self.ctx.rt.api.hip_free)(raw_ptr);
            }
            hip_check(self.ctx.rt, rc, "hipMemsetAsync")?;
        }
        Ok(HipSlice {
            ptr: raw_ptr as u64,
            len,
            owned: true,
            stream: self.clone(),
            _marker: PhantomData,
        })
    }

    pub fn memset_zeros<T: DeviceRepr + ValidAsZeroBits>(
        self: &Arc<Self>,
        dst_ptr: u64,
        dst_len: usize,
    ) -> Result<(), HipError> {
        if dst_len == 0 {
            return Ok(());
        }
        self.ctx.bind_to_thread()?;
        let bytes = dst_len * std::mem::size_of::<T>();
        let rc = unsafe { (self.ctx.rt.api.hip_memset_async)(dst_ptr as *mut c_void, 0, bytes, self.raw) };
        hip_check(self.ctx.rt, rc, "hipMemsetAsync")
    }

    pub fn clone_htod<T: DeviceRepr>(
        self: &Arc<Self>,
        src: &[T],
    ) -> Result<HipSlice<T>, HipError> {
        self.ctx.bind_to_thread()?;
        let copy_bytes = std::mem::size_of_val(src);
        let alloc_bytes = copy_bytes.max(4);
        let mut raw_ptr: *mut c_void = ptr::null_mut();
        let rc = unsafe { (self.ctx.rt.api.hip_malloc)(&mut raw_ptr, alloc_bytes) };
        hip_check(self.ctx.rt, rc, "hipMalloc")?;
        let slice = HipSlice {
            ptr: raw_ptr as u64,
            len: src.len(),
            owned: true,
            stream: self.clone(),
            _marker: PhantomData,
        };
        if copy_bytes > 0 {
            self.memcpy_htod_raw(src, slice.ptr, slice.len)?;
        }
        Ok(slice)
    }

    pub fn memcpy_htod_raw<T: DeviceRepr>(
        self: &Arc<Self>,
        src: &[T],
        dst_ptr: u64,
        dst_len: usize,
    ) -> Result<(), HipError> {
        assert!(dst_len >= src.len(), "memcpy_htod: dst smaller than src");
        if src.is_empty() {
            return Ok(());
        }
        self.ctx.bind_to_thread()?;
        let bytes = std::mem::size_of_val(src);
        let rc = unsafe {
            (self.ctx.rt.api.hip_memcpy_async)(
                dst_ptr as *mut c_void,
                src.as_ptr() as *const c_void,
                bytes,
                HIP_MEMCPY_HOST_TO_DEVICE,
                self.raw,
            )
        };
        hip_check(self.ctx.rt, rc, "hipMemcpyAsync(HtoD)")?;
        // Synchronize immediately so pageable `&[T]` cannot be freed/mutated before DMA finishes.
        self.synchronize()
    }

    pub fn clone_dtoh<T: DeviceRepr + ValidAsZeroBits>(
        self: &Arc<Self>,
        src_ptr: u64,
        src_len: usize,
    ) -> Result<Vec<T>, HipError> {
        let mut dst = Vec::with_capacity(src_len);
        // SAFETY: `ValidAsZeroBits` ensures zeroed bytes are valid `T`, and `memcpy_dtoh_raw`
        // fills all `src_len` elements or returns an error before `dst` is returned.
        dst.resize_with(src_len, || unsafe { std::mem::zeroed() });
        self.memcpy_dtoh_raw(src_ptr, src_len, &mut dst)?;
        Ok(dst)
    }

    pub fn memcpy_dtoh_raw<T: DeviceRepr>(
        self: &Arc<Self>,
        src_ptr: u64,
        src_len: usize,
        dst: &mut [T],
    ) -> Result<(), HipError> {
        assert!(dst.len() >= src_len, "memcpy_dtoh: dst smaller than src");
        if src_len == 0 {
            return Ok(());
        }
        self.ctx.bind_to_thread()?;
        let bytes = src_len * std::mem::size_of::<T>();
        let rc = unsafe {
            (self.ctx.rt.api.hip_memcpy_async)(
                dst.as_mut_ptr() as *mut c_void,
                src_ptr as *const c_void,
                bytes,
                HIP_MEMCPY_DEVICE_TO_HOST,
                self.raw,
            )
        };
        hip_check(self.ctx.rt, rc, "hipMemcpyAsync(DtoH)")?;
        self.synchronize()
    }

    pub fn memcpy_dtod_raw<T>(
        self: &Arc<Self>,
        src_ptr: u64,
        src_len: usize,
        dst_ptr: u64,
        dst_len: usize,
    ) -> Result<(), HipError> {
        assert!(dst_len >= src_len, "memcpy_dtod: dst smaller than src");
        if src_len == 0 {
            return Ok(());
        }
        self.ctx.bind_to_thread()?;
        let bytes = src_len * std::mem::size_of::<T>();
        let rc = unsafe {
            (self.ctx.rt.api.hip_memcpy_async)(
                dst_ptr as *mut c_void,
                src_ptr as *const c_void,
                bytes,
                HIP_MEMCPY_DEVICE_TO_DEVICE,
                self.raw,
            )
        };
        hip_check(self.ctx.rt, rc, "hipMemcpyAsync(DtoD)")
    }

    pub fn begin_capture(&self, mode: CaptureMode) -> Result<(), HipError> {
        self.ctx.bind_to_thread()?;
        let hip_mode = match mode {
            CaptureMode::Global => HIP_STREAM_CAPTURE_MODE_GLOBAL,
            CaptureMode::ThreadLocal => HIP_STREAM_CAPTURE_MODE_THREAD_LOCAL,
            CaptureMode::Relaxed => HIP_STREAM_CAPTURE_MODE_RELAXED,
        };
        let rc = unsafe { (self.ctx.rt.api.hip_stream_begin_capture)(self.raw, hip_mode) };
        hip_check(self.ctx.rt, rc, "hipStreamBeginCapture")
    }

    pub fn end_capture(
        self: &Arc<Self>,
        _flags: GraphInstantiateFlags,
    ) -> Result<Option<HipGraph>, HipError> {
        self.ctx.bind_to_thread()?;
        let mut graph: HipGraphRaw = ptr::null_mut();
        let rc = unsafe { (self.ctx.rt.api.hip_stream_end_capture)(self.raw, &mut graph) };
        hip_check(self.ctx.rt, rc, "hipStreamEndCapture")?;
        if graph.is_null() {
            return Ok(None);
        }
        let mut exec: HipGraphExecRaw = ptr::null_mut();
        let rc = unsafe {
            (self.ctx.rt.api.hip_graph_instantiate)(
                &mut exec,
                graph,
                ptr::null_mut(),
                ptr::null_mut(),
                0,
            )
        };
        unsafe {
            let _ = (self.ctx.rt.api.hip_graph_destroy)(graph);
        }
        hip_check(self.ctx.rt, rc, "hipGraphInstantiate")?;
        Ok(Some(HipGraph {
            exec,
            stream: self.clone(),
        }))
    }

    pub fn launch_builder<'a>(&'a self, func: &'a HipFunction) -> HipLaunchArgs<'a> {
        HipLaunchArgs {
            stream: self,
            func,
            args: Vec::new(),
        }
    }
}

#[derive(Debug)]
pub struct HipModule {
    raw: HipModuleRaw,
    ctx: Arc<HipContext>,
}

unsafe impl Send for HipModule {}
unsafe impl Sync for HipModule {}

impl Drop for HipModule {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            let _ = self.ctx.bind_to_thread();
            unsafe {
                let _ = (self.ctx.rt.api.hip_module_unload)(self.raw);
            }
            self.raw = ptr::null_mut();
        }
    }
}

impl HipModule {
    pub fn load_function(self: &Arc<Self>, fn_name: &str) -> Result<HipFunction, HipError> {
        self.ctx.bind_to_thread()?;
        let c_name = CString::new(fn_name)
            .map_err(|_| HipError::new(0, "kernel name contains interior NUL byte"))?;
        let mut raw: HipFunctionRaw = ptr::null_mut();
        let rc = unsafe {
            (self.ctx.rt.api.hip_module_get_function)(&mut raw, self.raw, c_name.as_ptr())
        };
        hip_check(self.ctx.rt, rc, &format!("hipModuleGetFunction({fn_name})"))?;
        Ok(HipFunction {
            raw,
            module: self.clone(),
        })
    }
}

#[derive(Clone, Debug)]
pub struct HipFunction {
    raw: HipFunctionRaw,
    module: Arc<HipModule>,
}

unsafe impl Send for HipFunction {}
unsafe impl Sync for HipFunction {}

impl HipFunction {
    pub fn shared_size_bytes(&self) -> Result<i32, HipError> {
        self.module.ctx.bind_to_thread()?;
        let Some(get_attr) = self.module.ctx.rt.api.hip_func_get_attribute else {
            return Ok(0);
        };
        let mut val: c_int = 0;
        let rc = unsafe { get_attr(&mut val, HIP_FUNC_ATTRIBUTE_SHARED_SIZE_BYTES, self.raw) };
        hip_check(self.module.ctx.rt, rc, "hipFuncGetAttribute(SHARED_SIZE)")?;
        Ok(val)
    }

    pub fn set_max_dynamic_shared_size(&self, bytes: usize) -> Result<(), HipError> {
        self.module.ctx.bind_to_thread()?;
        let static_lds = self.shared_size_bytes().unwrap_or(0).max(0) as usize;
        if static_lds + bytes > RDNA3_MAX_LDS_BYTES {
            return Err(HipError::new(
                0,
                format!(
                    "dynamic LDS request ({static_lds} static + {bytes} dynamic = {}) exceeds 64 KiB LDS limit",
                    static_lds + bytes
                ),
            ));
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct HipSlice<T> {
    ptr: u64,
    len: usize,
    owned: bool,
    stream: Arc<HipStream>,
    _marker: PhantomData<T>,
}

unsafe impl<T: Send> Send for HipSlice<T> {}
unsafe impl<T: Sync> Sync for HipSlice<T> {}

impl<T> Drop for HipSlice<T> {
    fn drop(&mut self) {
        if self.owned && self.ptr != 0 {
            let _ = self.stream.ctx.bind_to_thread();
            unsafe {
                let _ = (self.stream.ctx.rt.api.hip_free)(self.ptr as *mut c_void);
            }
            self.ptr = 0;
        }
    }
}

impl<T> HipSlice<T> {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn device_ptr(&self) -> u64 {
        self.ptr
    }

    pub(crate) fn ptr_arg(&self) -> *mut c_void {
        (&self.ptr) as *const u64 as *mut c_void
    }

    pub fn slice(&self, bounds: impl RangeBounds<usize>) -> HipView<'_, T> {
        let (start, end) = resolve_range(bounds, self.len);
        HipView {
            ptr: self.ptr + (start * std::mem::size_of::<T>()) as u64,
            len: end - start,
            _marker: PhantomData,
        }
    }

    pub fn slice_mut(&mut self, bounds: impl RangeBounds<usize>) -> HipViewMut<'_, T> {
        let (start, end) = resolve_range(bounds, self.len);
        HipViewMut {
            ptr: self.ptr + (start * std::mem::size_of::<T>()) as u64,
            len: end - start,
            _marker: PhantomData,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct HipView<'a, T> {
    ptr: u64,
    len: usize,
    _marker: PhantomData<&'a [T]>,
}

impl<'a, T> HipView<'a, T> {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn device_ptr(&self) -> u64 {
        self.ptr
    }

    pub(crate) fn ptr_arg(&self) -> *mut c_void {
        (&self.ptr) as *const u64 as *mut c_void
    }

    pub fn slice(&self, bounds: impl RangeBounds<usize>) -> HipView<'a, T> {
        let (start, end) = resolve_range(bounds, self.len);
        HipView {
            ptr: self.ptr + (start * std::mem::size_of::<T>()) as u64,
            len: end - start,
            _marker: PhantomData,
        }
    }
}

#[derive(Debug)]
pub struct HipViewMut<'a, T> {
    ptr: u64,
    len: usize,
    _marker: PhantomData<&'a mut [T]>,
}

impl<'a, T> HipViewMut<'a, T> {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn device_ptr(&self) -> u64 {
        self.ptr
    }

    pub(crate) fn ptr_arg(&self) -> *mut c_void {
        (&self.ptr) as *const u64 as *mut c_void
    }

    pub fn slice(&self, bounds: impl RangeBounds<usize>) -> HipView<'_, T> {
        let (start, end) = resolve_range(bounds, self.len);
        HipView {
            ptr: self.ptr + (start * std::mem::size_of::<T>()) as u64,
            len: end - start,
            _marker: PhantomData,
        }
    }

    pub fn slice_mut(&mut self, bounds: impl RangeBounds<usize>) -> HipViewMut<'_, T> {
        let (start, end) = resolve_range(bounds, self.len);
        HipViewMut {
            ptr: self.ptr + (start * std::mem::size_of::<T>()) as u64,
            len: end - start,
            _marker: PhantomData,
        }
    }
}

pub struct HipLaunchArgs<'a> {
    stream: &'a HipStream,
    func: &'a HipFunction,
    args: Vec<*mut c_void>,
}

impl<'a> HipLaunchArgs<'a> {
    #[inline(always)]
    pub(crate) fn push_raw_arg(&mut self, ptr: *mut c_void) {
        self.args.push(ptr);
    }

    pub unsafe fn launch(&mut self, cfg: LaunchConfig) -> Result<(), HipError> {
        self.stream.ctx.bind_to_thread()?;
        let params = if self.args.is_empty() {
            ptr::null_mut()
        } else {
            self.args.as_mut_ptr()
        };
        let rc = unsafe {
            (self.stream.ctx.rt.api.hip_module_launch_kernel)(
                self.func.raw,
                cfg.grid_dim.0,
                cfg.grid_dim.1,
                cfg.grid_dim.2,
                cfg.block_dim.0,
                cfg.block_dim.1,
                cfg.block_dim.2,
                cfg.shared_mem_bytes,
                self.stream.raw,
                params,
                ptr::null_mut(),
            )
        };
        hip_check(self.stream.ctx.rt, rc, "hipModuleLaunchKernel")
    }
}

pub struct HipGraph {
    exec: HipGraphExecRaw,
    stream: Arc<HipStream>,
}

unsafe impl Send for HipGraph {}
unsafe impl Sync for HipGraph {}

impl Drop for HipGraph {
    fn drop(&mut self) {
        if !self.exec.is_null() {
            let _ = self.stream.ctx.bind_to_thread();
            unsafe {
                let _ = (self.stream.ctx.rt.api.hip_graph_exec_destroy)(self.exec);
            }
            self.exec = ptr::null_mut();
        }
    }
}

impl HipGraph {
    pub fn launch(&self) -> Result<(), HipError> {
        self.stream.ctx.bind_to_thread()?;
        let rc = unsafe { (self.stream.ctx.rt.api.hip_graph_launch)(self.exec, self.stream.raw) };
        hip_check(self.stream.ctx.rt, rc, "hipGraphLaunch")
    }
}

pub struct HipEvent {
    raw: HipEventRaw,
    ctx: Arc<HipContext>,
}

unsafe impl Send for HipEvent {}
unsafe impl Sync for HipEvent {}

impl Drop for HipEvent {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            let _ = self.ctx.bind_to_thread();
            unsafe {
                let _ = (self.ctx.rt.api.hip_event_destroy)(self.raw);
            }
            self.raw = ptr::null_mut();
        }
    }
}

impl HipEvent {
    pub fn record(&self, stream: &HipStream) -> Result<(), HipError> {
        self.ctx.bind_to_thread()?;
        let rc = unsafe { (self.ctx.rt.api.hip_event_record)(self.raw, stream.raw) };
        hip_check(self.ctx.rt, rc, "hipEventRecord")
    }

    pub fn elapsed_ms(&self, end: &HipEvent) -> Result<f32, HipError> {
        self.ctx.bind_to_thread()?;
        let mut ms = 0.0f32;
        let rc =
            unsafe { (self.ctx.rt.api.hip_event_elapsed_time)(&mut ms, self.raw, end.raw) };
        hip_check(self.ctx.rt, rc, "hipEventElapsedTime")?;
        Ok(ms)
    }
}

pub struct HipPinnedBuf {
    rt: &'static HipRuntime,
    ctx: Arc<HipContext>,
    ptr: *mut f32,
    len: usize,
}

unsafe impl Send for HipPinnedBuf {}
unsafe impl Sync for HipPinnedBuf {}

impl HipPinnedBuf {
    pub fn new(ctx: &Arc<HipContext>, len: usize) -> Result<Self, HipError> {
        ctx.bind_to_thread()?;
        let bytes = len.max(1).checked_mul(4).ok_or_else(|| {
            HipError::new(0, "hipHostMalloc: byte length overflow")
        })?;
        let mut raw: *mut c_void = ptr::null_mut();
        let rc = unsafe { (ctx.rt.api.hip_host_malloc)(&mut raw, bytes, 0) };
        hip_check(ctx.rt, rc, "hipHostMalloc")?;
        Ok(Self {
            rt: ctx.rt,
            ctx: ctx.clone(),
            ptr: raw as *mut f32,
            len,
        })
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn as_slice(&self) -> &[f32] {
        if self.len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
        }
    }

    pub fn as_mut_slice(&mut self) -> &mut [f32] {
        if self.len == 0 {
            &mut []
        } else {
            unsafe { std::slice::from_raw_parts_mut(self.ptr, self.len) }
        }
    }
}

impl Drop for HipPinnedBuf {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            let _ = self.ctx.bind_to_thread();
            unsafe {
                let _ = (self.rt.api.hip_host_free)(self.ptr as *mut c_void);
            }
            self.ptr = ptr::null_mut();
        }
    }
}
