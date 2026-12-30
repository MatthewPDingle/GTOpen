//! The part of `cudarc::nvrtc` the engines use, by AMD's compiler: the same
//! kernel text, with prelude.h in front, compiled for the AMD card.
//!
//! The two steps are the ones AMD's hipRTC 7.2 takes (it says so with
//! `AMD_COMGR_EMIT_VERBOSE_LOGS=1`), with its options. The compiler keeps what
//! it made in a folder of its own and is fast the next time.

use std::{
    ffi::{c_char, c_int, CStr, CString},
    fmt,
    ptr::null_mut,
    sync::{Arc, Mutex, MutexGuard},
};

use super::{
    card,
    library::{Compiler, Item},
};

/// What the kernels lack on AMD.
const PRELUDE: &str = include_str!("prelude.h");

/// A compiled program (cudarc's name for one).
#[derive(Clone)]
pub struct Ptx {
    pub(super) code: Arc<Vec<u8>>,
    /// What the compiler said although it succeeded.
    pub log: String,
}

/// Has the fields the engines set. They name an NVIDIA architecture, so
/// nothing in here is for AMD: the card itself says what to compile for.
#[derive(Clone, Debug, Default)]
pub struct CompileOptions {
    pub arch: Option<&'static str>,
    pub options: Vec<String>,
}

/// In words for the player.
#[derive(Clone)]
pub struct CompileError {
    why: String,
    /// What the compiler said, where it was asked.
    pub(super) log: String,
}

impl fmt::Debug for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // (some reasons name it themselves)
        if self.why.starts_with("AMD") {
            return f.write_str(&self.why);
        }
        write!(f, "AMD kernel compiler: {}", self.why)
    }
}

impl From<String> for CompileError {
    fn from(why: String) -> Self {
        let log = String::new();
        CompileError { why, log }
    }
}

/// Kernels of three players (now bundled directly in `multiway::gpu::KERNELS`).
#[cfg(test)]
const THREE: &str = include_str!("three.cu");

/// The text the compiler gets. Line numbers in its messages are the kernel file's.
///
/// `multiway::gpu::KERNELS` already appends `hip/three.cu`. `mw_up_show` is left
/// for ranges too wide for the one in there, always in its lean layout: which
/// numbers it reads from shared memory is then known to the compiler. An AMD
/// card is slow at reading an address that can lie in shared memory or not.
fn program_text(source: &str) -> String {
    let text = format!("{PRELUDE}\n#line 1 \"kernels.cu\"\n{source}");
    let Some((before, after)) = text.split_once("int lean)") else {
        return text;
    };
    let after = after.replacen('{', "{ const int lean = 1;", 1);
    format!("{before}int){after}")
}

/// Options for a card of `arch`. Waves of 32 are the compiler's default from
/// gfx10 on (check.rs asks the compiled code). HIP's headers are not there, and
/// prelude.h does without them.
fn options(arch: &str) -> Vec<String> {
    vec![
        "-O3".into(),
        "-nogpuinc".into(),
        format!("--offload-arch={arch}"),
    ]
}

pub fn compile_ptx_with_opts<S: AsRef<str>>(
    source: S,
    _options: CompileOptions,
) -> Result<Ptx, CompileError> {
    let source = source.as_ref();
    let card = card::card()?;
    card::bind(card)?;
    if card.arch.is_empty() {
        let name = &card.name;
        return Err(format!("AMD's driver does not say which kind of card the {name} is").into());
    }
    let compiler = card::compiler()?;
    let number = number(source);
    {
        let mut in_vain = in_vain();
        if let Some(at) = in_vain.iter().position(|(n, _)| *n == number) {
            // (the last one asked for stands last)
            in_vain[at..].rotate_left(1);
            return Err(in_vain[in_vain.len() - 1].1.clone());
        }
    }
    compile_with(compiler, &program_text(source), &card.arch).map_err(|log| {
        let why = format!(
            "AMD's graphics driver cannot compile GTOpen's programs for this card ({}). A newer \
             driver may help: install it from AMD's website, then stop GTOpen and start it again",
            card.arch
        );
        let refused = CompileError { why, log };
        in_vain().push((number, refused.clone()));
        refused
    })
}

/// A number made of a program's text (FNV-1a).
fn number(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

/// What the compiler did not take, by the text's number, the last one asked for
/// at the end: asked again it says the same, after some seconds.
fn in_vain() -> MutexGuard<'static, Vec<(u64, CompileError)>> {
    static IN_VAIN: Mutex<Vec<(u64, CompileError)>> = Mutex::new(Vec::new());
    IN_VAIN.lock().unwrap_or_else(|p| p.into_inner())
}

/// What the compiler said, if something failed (`why`) because it does not take
/// a text: it will fail as long as this program runs.
pub(super) fn for_good(why: &str) -> Option<String> {
    let in_vain = in_vain();
    let found = in_vain.iter().rev().find(|(_, e)| why.contains(&e.why));
    found.map(|(_, e)| e.log.clone())
}

/// Once more with less optimization if it fails: for RX 5000 and 6000 cards
/// AMD's optimizer (ROCm 7.2) makes an instruction out of gpu/kernels_q.cu that
/// it then refuses itself.
fn compile_with(compiler: &Compiler, source: &str, arch: &str) -> Result<Ptx, String> {
    let options = options(arch);
    compile_once(compiler, source, arch, &options).or_else(|why| {
        let less = [&options[..], &["-O1".into()]].concat();
        let made = compile_once(compiler, source, arch, &less).map_err(|_| why.clone())?;
        let log = format!("this is with -O1. Without it:\n{why}");
        Ok(Ptx { log, ..made })
    })
}

/// Kinds of data in amd_comgr.h.
const SOURCE: c_int = 1;
const LOG: c_int = 5;
const OBJECT: c_int = 7; // RELOCATABLE
const PROGRAM: c_int = 8; // EXECUTABLE

/// What else has a number there. Version 3 left some out, so that the others
/// moved up.
#[derive(Clone, Copy)]
enum Step {
    /// AMD_COMGR_ACTION_COMPILE_SOURCE_TO_RELOCATABLE
    Compile,
    /// AMD_COMGR_ACTION_LINK_RELOCATABLE_TO_EXECUTABLE
    Link,
}

impl Step {
    /// The step's number and the one of the language HIP.
    fn numbers(self, compiler: &Compiler) -> (c_int, c_int) {
        let old = !compiler.new_numbers();
        let step = match (self, old) {
            (Step::Compile, true) => 0x10,
            (Step::Compile, false) => 0xD,
            (Step::Link, true) => 0x9,
            (Step::Link, false) => 0x7,
        };
        (step, if old { 4 } else { 3 })
    }
}

fn compile_once(
    compiler: &Compiler,
    source: &str,
    arch: &str,
    options: &[String],
) -> Result<Ptx, String> {
    let given = (SOURCE, c"gtopen.cu", source.as_bytes());
    let (object, log) = step(compiler, Step::Compile, given, OBJECT, arch, options)?;
    let given = (OBJECT, c"gtopen.o", &object[..]);
    let (code, _) = step(compiler, Step::Link, given, PROGRAM, arch, &[])?;
    Ok(Ptx {
        code: Arc::new(code),
        log,
    })
}

/// Something the compiler made, given back when it is no longer needed.
struct Held(Item, unsafe extern "C" fn(Item) -> c_int);

impl Drop for Held {
    fn drop(&mut self) {
        // SAFETY: the call that belongs to the one that made it. It takes 0, for
        // when that failed.
        unsafe { (self.1)(self.0) };
    }
}

/// One step of the compiler: `given`, a kind of data with a name, becomes one of
/// the kind `wanted`. With what it said.
fn step(
    c: &Compiler,
    what: Step,
    (kind, name, bytes): (c_int, &CStr, &[u8]),
    wanted: c_int,
    arch: &str,
    options: &[String],
) -> Result<(Vec<u8>, String), String> {
    macro_rules! ask {
        ($call:ident, $($argument:expr),*) => {
            c.check(stringify!($call), (c.$call)($($argument),*))
        };
    }
    let (what, language) = what.numbers(c);
    let plain = |text: String| CString::new(text).expect("plain text");
    let isa = plain(format!("amdgcn-amd-amdhsa--{arch}"));
    let kept: Vec<CString> = options.iter().cloned().map(plain).collect();
    let words: Vec<*const c_char> = kept.iter().map(|o| o.as_ptr()).collect();
    let nothing = Item::default;
    // SAFETY: what is made here and what the pointers point to live until the
    // end of the function; buffers have the sizes named.
    unsafe {
        let mut data = Held(nothing(), c.amd_comgr_release_data);
        ask!(amd_comgr_create_data, kind, &mut data.0)?;
        ask!(
            amd_comgr_set_data,
            data.0,
            bytes.len(),
            bytes.as_ptr().cast()
        )?;
        ask!(amd_comgr_set_data_name, data.0, name.as_ptr())?;
        let mut from = Held(nothing(), c.amd_comgr_destroy_data_set);
        ask!(amd_comgr_create_data_set, &mut from.0)?;
        ask!(amd_comgr_data_set_add, from.0, data.0)?;
        let mut to = Held(nothing(), c.amd_comgr_destroy_data_set);
        ask!(amd_comgr_create_data_set, &mut to.0)?;

        let mut how = Held(nothing(), c.amd_comgr_destroy_action_info);
        ask!(amd_comgr_create_action_info, &mut how.0)?;
        ask!(amd_comgr_action_info_set_isa_name, how.0, isa.as_ptr())?;
        ask!(amd_comgr_action_info_set_language, how.0, language)?;
        ask!(
            amd_comgr_action_info_set_option_list,
            how.0,
            words.as_ptr(),
            words.len()
        )?;
        ask!(amd_comgr_action_info_set_logging, how.0, true)?;
        let done = ask!(amd_comgr_do_action, what, how.0, from.0, to.0);

        let first = |kind: c_int| {
            let mut data = Held(nothing(), c.amd_comgr_release_data);
            ask!(amd_comgr_action_data_get_data, to.0, kind, 0, &mut data.0)?;
            let mut size = 0usize;
            ask!(amd_comgr_get_data, data.0, &mut size, null_mut())?;
            let mut bytes = vec![0u8; size];
            ask!(
                amd_comgr_get_data,
                data.0,
                &mut size,
                bytes.as_mut_ptr().cast()
            )?;
            Ok::<_, String>(bytes)
        };
        let log = first(LOG).unwrap_or_default();
        let log = String::from_utf8_lossy(&log);
        let log = log.trim_matches(['\0', '\n', ' ']).to_string();
        match done.and_then(|()| first(wanted)) {
            Ok(made) => Ok((made, log)),
            Err(e) => Err(format!(
                "{e}\noptions: {}\ncompiler log:\n{log}",
                options.join(" ")
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kernels_reach_the_compiler_as_they_are() {
        let kernels = include_str!("../gpu/kernels.cu");
        let text = program_text(kernels);
        assert!(text.ends_with(kernels));
        assert_eq!(text.matches("#line 1 ").count(), 1);
        assert!(!text.contains('\0'));
    }

    /// What the compiler refused is known by the words it is told with, however
    /// they are wrapped.
    #[test]
    fn a_refused_text_is_remembered() {
        let (why, log) = ("AMD's driver cannot compile this", "error: no".to_string());
        let refused = CompileError {
            why: why.into(),
            log: log.clone(),
        };
        in_vain().push((u64::MAX, refused.clone()));
        assert_eq!(for_good(&format!("a flop: {refused:?}")), Some(log));
        assert_eq!(for_good("a flop: out of memory"), None);
        in_vain().retain(|(number, _)| *number != u64::MAX);
    }

    /// AMD's own kernels of three players come after the others, which stay as
    /// they are but for `mw_up_show`, now always in its lean layout.
    #[test]
    fn own_kernels_of_three_players_are_added() {
        let kernels = crate::multiway::gpu::KERNELS;
        let text = program_text(kernels);
        assert!(text.ends_with(THREE));
        let lean = "int)\n{ const int lean = 1;";
        assert_eq!(text.matches(lean).count(), 1);
        assert!(text.replace(lean, "int lean)\n{").contains(kernels));
    }

    /// AMD's own compiler takes every kernel, for every card it may meet, and
    /// makes waves of 32 of them. Needs its libraries, but no card.
    #[test]
    #[ignore = "needs AMD's compiler"]
    fn amds_compiler_takes_every_kernel() {
        let compiler = card::compiler()
            .unwrap_or_else(|e| panic!("{e}\n{:#?}", crate::hip::library::libraries().tried));
        for arch in [
            "gfx1010", "gfx1030", "gfx1100", "gfx1101", "gfx1200", "gfx1201",
        ] {
            for (name, source) in crate::hip::texts().unwrap() {
                let start = std::time::Instant::now();
                let made = compile_with(compiler, &program_text(&source), arch)
                    .unwrap_or_else(|e| panic!("{name} for {arch}: {e}"));
                // the code object's notes: a key, then 32 as one byte
                let key = b".wavefront_size";
                let waves: Vec<u8> = made
                    .code
                    .windows(key.len() + 1)
                    .filter(|w| w.starts_with(key))
                    .map(|w| w[key.len()])
                    .collect();
                let kernels = source.matches("extern \"C\" __global__ ").count();
                println!(
                    "{arch} {name}: {} KB, {} kernels ({kernels} in the text), {:.1} s{}",
                    made.code.len() / 1024,
                    waves.len(),
                    start.elapsed().as_secs_f64(),
                    if made.log.is_empty() {
                        String::new()
                    } else {
                        format!("; it said:\n{}", made.log)
                    }
                );
                assert!(
                    !waves.is_empty() && waves.iter().all(|&w| w == 32),
                    "{waves:?}"
                );
            }
        }
    }
}
