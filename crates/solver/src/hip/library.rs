//! AMD's HIP runtime and its compiler (comgr, the "code object manager"),
//! found and loaded while the program runs: building GTOpen needs nothing from
//! AMD, and a computer without the libraries just has no AMD card.
//!
//! On Windows both come with the graphics driver and lie in System32:
//! `amdhip64_7.dll` with `amd_comgr_3.dll`, or `amdhip64_6.dll` with
//! `amd_comgr_2.dll` in drivers from before May 2026 and in the ones AMD still
//! makes for the RX 5000 and 6000 cards. hipRTC, which compiles for programs
//! that follow AMD's documentation, is not always there. All it does is what
//! `nvrtc` here asks comgr itself (docs/amd-cards.md).

use std::{
    ffi::{c_char, c_int, c_uint, c_void, CStr},
    path::{Path, PathBuf},
    sync::OnceLock,
};

use libloading::Library;

use super::pieces::{Access, Kind};

/// Major versions of the runtime whose calls are the ones declared here, the
/// one to try first in front, each with those of the compiler: the one that
/// comes with it first. (nvrtc.rs knows how 2 and 3 differ.)
const MAJORS: [(u32, [usize; 2]); 2] = [(7, [3, 2]), (6, [2, 3])];

macro_rules! api {
    ($name:ident { $($call:ident: fn($($arg:ty),*) -> $ret:ty;)* }) => {
        #[allow(non_snake_case)]
        pub struct $name {
            $(pub $call: unsafe extern "C" fn($($arg),*) -> $ret,)*
        }

        impl $name {
            fn of(library: &Library) -> Result<$name, String> {
                Ok($name {
                    $($call: {
                        let name = concat!(stringify!($call), "\0");
                        // SAFETY: the signature is the one in AMD's header
                        // (hip_runtime_api.h, amd_comgr.h) of the majors above.
                        *unsafe { library.get(name.as_bytes()) }
                            .map_err(|e| format!("{} is missing: {e}", stringify!($call)))?
                    },)*
                })
            }
        }
    };
}

pub type Handle = *mut c_void;

api!(Runtime {
    hipInit: fn(c_uint) -> c_int;
    hipRuntimeGetVersion: fn(*mut c_int) -> c_int;
    hipDriverGetVersion: fn(*mut c_int) -> c_int;
    hipGetErrorName: fn(c_int) -> *const c_char;
    hipGetErrorString: fn(c_int) -> *const c_char;
    hipGetDeviceCount: fn(*mut c_int) -> c_int;
    hipSetDevice: fn(c_int) -> c_int;
    hipDeviceGetName: fn(*mut c_char, c_int, c_int) -> c_int;
    hipDeviceGetAttribute: fn(*mut c_int, c_int, c_int) -> c_int;
    hipDeviceTotalMem: fn(*mut usize, c_int) -> c_int;
    hipGetDevicePropertiesR0600: fn(*mut c_void, c_int) -> c_int;
    hipMemGetInfo: fn(*mut usize, *mut usize) -> c_int;
    hipMalloc: fn(*mut *mut c_void, usize) -> c_int;
    hipFree: fn(*mut c_void) -> c_int;
    hipHostMalloc: fn(*mut *mut c_void, usize, c_uint) -> c_int;
    hipHostFree: fn(*mut c_void) -> c_int;
    hipMemcpy: fn(*mut c_void, *const c_void, usize, c_int) -> c_int;
    hipMemset: fn(*mut c_void, c_int, usize) -> c_int;
    hipMemsetD32: fn(*mut c_void, c_int, usize) -> c_int;
    hipDeviceSynchronize: fn() -> c_int;
    hipModuleLoadData: fn(*mut Handle, *const c_void) -> c_int;
    hipModuleUnload: fn(Handle) -> c_int;
    hipModuleGetFunction: fn(*mut Handle, Handle, *const c_char) -> c_int;
    hipFuncGetAttribute: fn(*mut c_int, c_int, Handle) -> c_int;
    hipModuleLaunchKernel: fn(
        Handle, c_uint, c_uint, c_uint, c_uint, c_uint, c_uint, c_uint,
        Handle, *mut *mut c_void, *mut *mut c_void
    ) -> c_int;
});

// Memory by the piece (pieces.rs).
api!(Pages {
    hipMemAddressReserve: fn(*mut *mut c_void, usize, usize, *mut c_void, u64) -> c_int;
    hipMemAddressFree: fn(*mut c_void, usize) -> c_int;
    hipMemCreate: fn(*mut Handle, usize, *const Kind, u64) -> c_int;
    hipMemRelease: fn(Handle) -> c_int;
    hipMemMap: fn(*mut c_void, usize, usize, Handle, u64) -> c_int;
    hipMemUnmap: fn(*mut c_void, usize) -> c_int;
    hipMemSetAccess: fn(*mut c_void, usize, *const Access, usize) -> c_int;
});

/// Something of the compiler's own: data, a set of data, what to do with them.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Item(u64);

api!(Compiler {
    amd_comgr_get_version: fn(*mut usize, *mut usize) -> ();
    amd_comgr_status_string: fn(c_int, *mut *const c_char) -> c_int;
    amd_comgr_create_data: fn(c_int, *mut Item) -> c_int;
    amd_comgr_release_data: fn(Item) -> c_int;
    amd_comgr_set_data: fn(Item, usize, *const c_char) -> c_int;
    amd_comgr_set_data_name: fn(Item, *const c_char) -> c_int;
    amd_comgr_get_data: fn(Item, *mut usize, *mut c_char) -> c_int;
    amd_comgr_create_data_set: fn(*mut Item) -> c_int;
    amd_comgr_destroy_data_set: fn(Item) -> c_int;
    amd_comgr_data_set_add: fn(Item, Item) -> c_int;
    amd_comgr_action_data_get_data: fn(Item, c_int, usize, *mut Item) -> c_int;
    amd_comgr_create_action_info: fn(*mut Item) -> c_int;
    amd_comgr_destroy_action_info: fn(Item) -> c_int;
    amd_comgr_action_info_set_isa_name: fn(Item, *const c_char) -> c_int;
    amd_comgr_action_info_set_language: fn(Item, c_int) -> c_int;
    amd_comgr_action_info_set_option_list: fn(Item, *const *const c_char, usize) -> c_int;
    amd_comgr_action_info_set_logging: fn(Item, bool) -> c_int;
    amd_comgr_do_action: fn(c_int, Item, Item, Item) -> c_int;
});

/// Text of a C string the library owns.
pub fn text(p: *const c_char) -> String {
    if p.is_null() {
        return "?".into();
    }
    // SAFETY: the libraries return static, terminated strings here.
    unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
}

impl Runtime {
    /// How many cards it shows. None when it cannot be set up.
    fn cards(&self) -> c_int {
        let mut count = 0;
        // SAFETY: a plain call, and an out-pointer to a local.
        let asked = unsafe { [(self.hipInit)(0), (self.hipGetDeviceCount)(&mut count)] };
        match asked {
            [0, 0] => count,
            _ => 0,
        }
    }

    /// `call` answered `code`: an error in words unless it is 0.
    pub fn check(&self, call: &str, code: c_int) -> Result<(), String> {
        if code == 0 {
            return Ok(());
        }
        // SAFETY: takes any code.
        let (name, what) = unsafe {
            (
                text((self.hipGetErrorName)(code)),
                text((self.hipGetErrorString)(code)),
            )
        };
        Err(format!("{call} failed: {name} ({code}), {what}"))
    }
}

impl Compiler {
    pub fn check(&self, call: &str, code: c_int) -> Result<(), String> {
        if code == 0 {
            return Ok(());
        }
        let mut what = std::ptr::null();
        // SAFETY: takes any code, and an out-pointer to a local.
        unsafe { (self.amd_comgr_status_string)(code, &mut what) };
        Err(format!("{call} failed: {} ({code})", text(what)))
    }

    pub fn version(&self) -> (usize, usize) {
        let (mut major, mut minor) = (0, 0);
        // SAFETY: out-pointers to locals.
        unsafe { (self.amd_comgr_get_version)(&mut major, &mut minor) };
        (major, minor)
    }

    /// Whether its steps and languages have the numbers of version 3. AMD gave
    /// them out in November 2024 and called that version 3 in April 2025. What
    /// it built in between says 2.9, and there the old number of "compile" ends
    /// the whole program. Only the old languages go up to 5.
    pub fn new_numbers(&self) -> bool {
        match self.version() {
            (2, 0..=8) => false,
            (2, _) => !self.knows_language(5),
            _ => true,
        }
    }

    fn knows_language(&self, language: c_int) -> bool {
        let mut info = Item::default();
        // SAFETY: an out-pointer to a local. A number that is none is an error,
        // and so is giving back the 0 of an info that could not be made.
        unsafe {
            let made = (self.amd_comgr_create_action_info)(&mut info);
            let known = (self.amd_comgr_action_info_set_language)(info, language);
            (self.amd_comgr_destroy_action_info)(info);
            (made, known) == (0, 0)
        }
    }
}

/// The libraries as they were found.
pub struct Libraries {
    pub runtime: Result<Runtime, String>,
    /// Of the same library. A solve does without.
    pub pages: Result<Pages, String>,
    pub compiler: Result<Compiler, String>,
    /// Why they were left alone: a second program did not live through them.
    pub crashed: Option<String>,
    /// What was tried and what came of it, for hip-check.
    pub tried: Vec<String>,
}

/// Loaded once and kept until the program ends: a HIP library that is
/// unloaded while its threads run takes the program with it.
pub fn libraries() -> &'static Libraries {
    static LIBRARIES: OnceLock<Libraries> = OnceLock::new();
    LIBRARIES.get_or_init(|| {
        let mut tried = Vec::new();
        if let Err(why) = super::apart::may_look() {
            return Libraries {
                runtime: Err(why.clone()),
                pages: Err(why.clone()),
                compiler: Err(why.clone()),
                crashed: Some(why),
                tried,
            };
        }
        settle_runtime();
        let sdk = sdk_folders();
        let (runtime, pages, compiler) = match load_runtime(&sdk, &mut tried) {
            Ok((runtime, pages, majors)) => {
                (Ok(runtime), pages, load_compiler(&sdk, majors, &mut tried))
            }
            Err(e) => {
                let none = "not looked for: there is no HIP runtime".to_string();
                (Err(e), Err(none.clone()), Err(none))
            }
        };
        Libraries {
            runtime,
            pages,
            compiler,
            crashed: None,
            tried,
        }
    })
}

/// What AMD's runtime under Windows reads when it loads. Whoever set one of
/// these for the computer keeps it.
fn settle_runtime() {
    const SETTINGS: [(&str, &str); 2] = [
        // It has a kernel wait for the one before when both name the same block,
        // and takes two pieces of one buffer for two blocks. 0: every kernel
        // waits.
        ("GPU_NUM_MEM_DEPENDENCY", "0"),
        // MB it keeps of what is given back, for whoever asks for as much. An
        // eighth of the card without this, or as much of the computer's memory.
        ("GPU_RESOURCE_CACHE_SIZE", "64"),
    ];
    if cfg!(windows) {
        for (name, value) in SETTINGS {
            if std::env::var_os(name).is_none() {
                // SAFETY: Windows allows it from any thread.
                unsafe { std::env::set_var(name, value) };
            }
        }
    }
}

fn load(path: &Path) -> Result<Library, String> {
    #[cfg(windows)]
    {
        use libloading::os::windows::{Library as WinLibrary, LOAD_WITH_ALTERED_SEARCH_PATH};
        // A full path: look for what the library needs beside it.
        let flags = if path.is_absolute() {
            LOAD_WITH_ALTERED_SEARCH_PATH
        } else {
            0
        };
        // SAFETY: AMD's own libraries, by their published names.
        unsafe { WinLibrary::load_with_flags(path, flags) }
            .map(Library::from)
            .map_err(|e| said(&e))
    }
    #[cfg(not(windows))]
    // SAFETY: as above.
    unsafe { Library::new(path) }.map_err(|e| said(&e))
}

/// An error with what lies behind it (the Windows error text is there).
fn said(e: &dyn std::error::Error) -> String {
    match e.source() {
        Some(why) => format!("{e} ({why})"),
        None => e.to_string(),
    }
}

/// Where a HIP SDK keeps its libraries: where `HIP_PATH`, which its installer
/// sets, and `ROCM_PATH` point, then its usual places, the newest version
/// first. `start.sh` looks in the same ones to choose what it builds.
fn sdk_folders() -> Vec<PathBuf> {
    let sub = if cfg!(windows) { "bin" } else { "lib" };
    let home = if cfg!(windows) {
        std::env::var_os("ProgramFiles").map(|p| Path::new(&p).join("AMD").join("ROCm"))
    } else {
        Some(PathBuf::from("/opt"))
    };
    let named = ["HIP_PATH", "ROCM_PATH"]
        .into_iter()
        .filter_map(std::env::var_os)
        .filter(|path| !path.is_empty())
        .map(PathBuf::from);
    let mut folders = Vec::new();
    for sdk in named.chain(home.iter().flat_map(|home| installed(home))) {
        let folder = sdk.join(sub);
        if folder.is_dir() && !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    folders
}

/// The SDKs in the folder where AMD's installer puts them, the newest first:
/// on Windows `7.1`, else `rocm-7.2.0` and `rocm`, and in the newest versions
/// `rocm/core-10.2`.
fn installed(home: &Path) -> Vec<PathBuf> {
    let versions = |home: &Path, start: &str| -> Vec<(Vec<u32>, PathBuf)> {
        let entries = std::fs::read_dir(home).into_iter().flatten().flatten();
        entries
            .filter_map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                let number = name.strip_prefix(start)?.trim_start_matches('-');
                let version = number.split('.').filter_map(|n| n.parse().ok()).collect();
                Some((version, entry.path()))
            })
            .collect()
    };
    let mut sdks = if cfg!(windows) {
        versions(home, "")
    } else {
        [versions(home, "rocm"), versions(&home.join("rocm"), "core")].concat()
    };
    sdks.sort_by(|a, b| b.cmp(a));
    sdks.into_iter().map(|(_, sdk)| sdk).collect()
}

fn runtime_name(major: u32) -> String {
    if cfg!(windows) {
        format!("amdhip64_{major}.dll")
    } else if cfg!(target_os = "macos") {
        // there is none: the name of the stand-in in tools/hip
        format!("libamdhip64.{major}.dylib")
    } else {
        format!("libamdhip64.so.{major}")
    }
}

/// Windows' own folder of libraries, where a driver puts its.
pub fn system_folder() -> Option<PathBuf> {
    let windows = std::env::var_os("SystemRoot").filter(|_| cfg!(windows))?;
    Some(Path::new(&windows).join("System32"))
}

/// Where a library of this name can be: with the driver first, since that is
/// the one that fits it, then in an SDK. On Windows only by its whole path, or
/// one beside the program or in the folder it was started in would do as well.
fn places(name: &str, sdk: &[PathBuf]) -> Vec<PathBuf> {
    let driver = match system_folder() {
        Some(folder) => folder.join(name),
        None => PathBuf::from(name),
    };
    let sdk = sdk.iter().map(|folder| folder.join(name));
    [driver].into_iter().chain(sdk).collect()
}

/// The files among all the places where the libraries can be.
pub(super) fn files() -> Vec<PathBuf> {
    let sdk = sdk_folders();
    let runtimes = MAJORS.map(|(major, _)| places(&runtime_name(major), &sdk));
    let compilers = MAJORS[0].1.map(|major| compiler_places(&sdk, major));
    let mut files = [runtimes, compilers].concat().concat();
    files.retain(|path| path.is_file());
    files.sort();
    files.dedup();
    files
}

/// The first runtime that shows a card, the driver's own before the SDK's. An
/// SDK newer than the driver can come without support for an older card. When
/// none shows one, the first that could be loaded says what is wrong. In tests
/// `SOLVER_HIP=6` leaves out all but that version: a new driver has both.
#[allow(clippy::type_complexity)]
fn load_runtime(
    sdk: &[PathBuf],
    tried: &mut Vec<String>,
) -> Result<(Runtime, Result<Pages, String>, [usize; 2]), String> {
    let named = |&(major, compilers): &(u32, [usize; 2])| {
        places(&runtime_name(major), sdk)
            .into_iter()
            .enumerate()
            .map(move |(place, path)| (place > 0, path, compilers))
    };
    let only = std::env::var("SOLVER_HIP")
        .ok()
        .and_then(|major| major.parse().ok());
    let wanted = |&&(major, _): &&(u32, [usize; 2])| only.is_none_or(|only: u32| only == major);
    let mut all: Vec<_> = MAJORS.iter().filter(wanted).flat_map(named).collect();
    all.sort_by_key(|&(in_sdk, ..)| in_sdk);
    let (mut without_card, mut broken) = (None, None);
    for (_, path, compilers) in all {
        let loaded = load(&path).and_then(|library| {
            let runtime = Runtime::of(&library)?;
            let pages = Pages::of(&library);
            std::mem::forget(library); // see `libraries`
            Ok((runtime, pages))
        });
        match loaded {
            Ok((runtime, pages)) if runtime.cards() > 0 => {
                tried.push(format!("{}: loaded", path.display()));
                return Ok((runtime, pages, compilers));
            }
            Ok((runtime, pages)) => {
                tried.push(format!("{}: loaded, shows no card", path.display()));
                without_card.get_or_insert((runtime, pages, compilers));
            }
            Err(e) => {
                let what = format!("{}: {e}", path.display());
                if is_there(&path, &e) {
                    broken.get_or_insert_with(|| what.clone());
                }
                tried.push(what);
            }
        }
    }
    without_card.ok_or_else(|| match broken {
        Some(what) => format!("AMD's HIP runtime is here but cannot be loaded: {what}"),
        None => format!(
            "AMD's HIP runtime ({}) was not found: it comes with the AMD graphics driver",
            runtime_name(MAJORS[0].0)
        ),
    })
}

/// Whether the library that could not be loaded is there: then it is another one
/// it needs that is missing, or it is no library. For a bare name the loader of
/// Linux knows the folder, and its error names the file it did not find.
fn is_there(library: &Path, error: &str) -> bool {
    library.is_file() || library.is_relative() && !error.contains(&*library.to_string_lossy())
}

/// Where the compiler can be, the driver's own first. In an SDK for Windows it
/// is named after the SDK's version.
fn compiler_places(sdk: &[PathBuf], major: usize) -> Vec<PathBuf> {
    let name = if cfg!(windows) {
        format!("amd_comgr_{major}.dll")
    } else if cfg!(target_os = "macos") {
        format!("libamd_comgr.{major}.dylib") // the stand-in's
    } else {
        format!("libamd_comgr.so.{major}")
    };
    let mut places = places(&name, sdk);
    if cfg!(windows) {
        for folder in sdk {
            let files = std::fs::read_dir(folder).into_iter().flatten().flatten();
            places.extend(files.map(|file| file.path()).filter(|path| {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let name = name.to_ascii_lowercase();
                name.starts_with("amd_comgr") && name.ends_with(".dll")
            }));
        }
    }
    places
}

/// The first compiler of `majors`, in their order.
fn load_compiler(
    sdk: &[PathBuf],
    majors: [usize; 2],
    tried: &mut Vec<String>,
) -> Result<Compiler, String> {
    for wanted in majors {
        for path in compiler_places(sdk, wanted) {
            let loaded = load(&path).and_then(|library| {
                let compiler = Compiler::of(&library)?;
                let (major, minor) = compiler.version();
                if major != wanted {
                    return Err(format!("version {major}.{minor}, not {wanted}"));
                }
                std::mem::forget(library); // see `libraries`
                Ok((compiler, minor))
            });
            match loaded {
                Ok((compiler, minor)) => {
                    let numbers = match wanted == 2 && compiler.new_numbers() {
                        true => " with the numbers of version 3",
                        false => "",
                    };
                    let version = format!("version {wanted}.{minor}{numbers}");
                    tried.push(format!("{}: loaded, {version}", path.display()));
                    return Ok(compiler);
                }
                Err(e) => tried.push(format!("{}: {e}", path.display())),
            }
        }
    }
    Err(NO_COMPILER.into())
}

/// Shown to players.
const NO_COMPILER: &str = "AMD's compiler for the card's programs (amd_comgr) is not on this \
    computer. It comes with AMD's graphics driver: install the newest one from AMD's website, \
    then stop GTOpen and start it again";

#[cfg(all(test, not(windows)))]
mod tests {
    use super::*;

    #[test]
    fn every_place_amd_installs_to_is_found_the_newest_first() {
        let home = std::env::temp_dir().join(format!("gtopen-sdks-{}", std::process::id()));
        for sdk in [
            "rocm-6.4.1",
            "rocm-7.2.0",
            "rocm/core-10.2",
            "rocm/core-9.1",
            "rocm/extras-10",
            "other",
        ] {
            std::fs::create_dir_all(home.join(sdk)).unwrap();
        }
        let found = installed(&home);
        std::fs::remove_dir_all(&home).unwrap();
        let wanted = [
            "rocm/core-10.2",
            "rocm/core-9.1",
            "rocm-7.2.0",
            "rocm-6.4.1",
            "rocm",
        ];
        assert_eq!(found, wanted.map(|sdk| home.join(sdk)));
    }

    #[test]
    fn a_runtime_that_is_there_and_cannot_be_loaded_is_not_called_missing() {
        let why = |sdk: &[PathBuf]| load_runtime(sdk, &mut Vec::new()).err();
        let Some(none) = why(&[]) else {
            return println!("SKIPPED: this computer has AMD's runtime");
        };
        assert!(none.contains("was not found"), "{none}");
        let sdk = std::env::temp_dir().join(format!("gtopen-hip-{}", std::process::id()));
        std::fs::create_dir_all(&sdk).unwrap();
        let library = sdk.join(runtime_name(MAJORS[0].0));
        std::fs::write(&library, "no library").unwrap();
        let broken = why(std::slice::from_ref(&sdk)).unwrap();
        std::fs::remove_dir_all(&sdk).unwrap();
        let start = format!("cannot be loaded: {}: ", library.display());
        assert!(broken.contains(&start), "{broken}");
        // one that lacks another library, found by the loader itself
        let name = Path::new("libamdhip64.so.7");
        assert!(is_there(name, "libhsa-runtime64.so.1: cannot open"));
        assert!(!is_there(name, "libamdhip64.so.7: cannot open"));
    }
}
