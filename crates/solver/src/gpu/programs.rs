//! The programs the NVIDIA card runs (the `.cu` files), compiled for it.
//!
//! A checkout compiles each of them the first time it is needed, with
//! NVIDIA's runtime compiler (nvrtc), which the user installs. An installed
//! GTOpen (`crate::files`) brings them along compiled, so the card's driver
//! is all a player needs. The files hold PTX: the driver turns it into the
//! card's own code, whatever card it is, as long as it is not older than the
//! family the file was made for. That is also what happens to the text nvrtc
//! makes here, so both ways end in the same code.
//!
//! [`write`] makes the files when a package is built (installer/build.py)
//! and [`texts`] lists what they are made from. A program that is missing in
//! that list still works in a checkout, but an installed GTOpen has to solve
//! on the processor whatever needs it.

use cudarc::nvrtc::{CompileOptions, Ptx};
use std::path::Path;

use super::e;

/// Where the files are in a package.
pub const FOLDER: &str = "cache/card-programs";

pub(super) fn available() -> bool {
    crate::files::installed() && folder().is_dir()
}

/// What to say when neither the files nor nvrtc can give the card a program.
pub(super) fn missing() -> &'static str {
    if crate::files::installed() {
        super::INSTALL_AGAIN
    } else {
        super::NVRTC_MISSING_ERR
    }
}

/// (the package's own folder, never one that lies elsewhere)
fn folder() -> std::path::PathBuf {
    crate::files::root().join(FOLDER)
}

/// Why a program could not be had, in words for the user.
#[derive(Clone)]
pub struct CompileError(String);

impl std::fmt::Debug for CompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

pub(crate) fn compile_ptx_with_opts(
    source: impl AsRef<str>,
    options: CompileOptions,
) -> Result<Ptx, CompileError> {
    let source = source.as_ref();
    if let Some(ptx) = family(&options).and_then(|family| shipped(source, family)) {
        return Ok(ptx);
    }
    if std::env::var("SOLVER_NVRTC").is_ok_and(|v| v == "0") || !super::nvrtc_available() {
        return Err(CompileError(missing().into()));
    }
    cudarc::nvrtc::compile_ptx_with_opts(source, options)
        .map_err(|err| CompileError(format!("{err:?}")))
}

/// The card's family, when a program is asked for the way [`write`] makes them:
/// with no other option. One with options of its own is not among the files.
fn family(options: &CompileOptions) -> Option<u32> {
    let plain = CompileOptions {
        arch: options.arch,
        ..Default::default()
    };
    (*options == plain).then_some(())?;
    options.arch?.strip_prefix("compute_")?.parse().ok()
}

fn compile(source: &str, family: u32) -> Result<Ptx, String> {
    if !super::nvrtc_available() {
        return Err(super::NVRTC_MISSING_ERR.into());
    }
    // (cudarc wants the name for ever; one small leak per program)
    let arch: &'static str = Box::leak(format!("compute_{family}").into_boxed_str());
    cudarc::nvrtc::compile_ptx_with_opts(
        source,
        CompileOptions {
            arch: Some(arch),
            ..Default::default()
        },
    )
    .map_err(e)
}

/// The file with `source` compiled for `family`. The name has a number made
/// of the text (FNV-1a), so a file whose text has changed since is not found.
/// A checkout on Windows may end its lines with CR and LF, which means the
/// same.
fn file_name(source: &str, family: u32) -> String {
    let number = source
        .bytes()
        .filter(|&b| b != b'\r')
        .fold(0xcbf2_9ce4_8422_2325_u64, |h, b| {
            (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
        });
    format!("compute_{family}-{number:016x}.ptx")
}

/// The file made for the newest family that is not newer than the card's.
fn shipped(source: &str, family: u32) -> Option<Ptx> {
    find(&folder(), source, family).map(Ptx::from_src)
}

fn find(folder: &Path, source: &str, family: u32) -> Option<String> {
    let any = file_name(source, 0);
    let ending = any.strip_prefix("compute_0")?;
    let newest = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter_map(|file| {
            let name = file.file_name();
            let made_for = name.to_str()?.strip_prefix("compute_")?;
            made_for.strip_suffix(ending)?.parse().ok()
        })
        .filter(|&made_for: &u32| made_for <= family)
        .max()?;
    // (a file that a power cut left behind can be all zeros)
    std::fs::read_to_string(folder.join(file_name(source, newest)))
        .ok()
        .filter(|ptx| !ptx.is_empty() && !ptx.contains('\0'))
}

/// Every program GTOpen can need, by name, the ones most solves use in front
/// ([`make_ready`] takes them in this order).
pub fn texts() -> Result<Vec<(&'static str, String)>, String> {
    let mut texts = vec![("two players", include_str!("kernels.cu").to_string())];
    texts.extend(crate::preflop::gpu::kernel_texts()?);
    let more: [(&'static str, &str); 6] = [
        ("two players, small numbers", include_str!("kernels_q.cu")),
        ("three players", crate::multiway::gpu::KERNELS),
        (
            "three players, small numbers",
            crate::multiway::gpu::SMALL_KERNELS,
        ),
        ("four players", crate::multiway4::gpu::KERNELS),
        (
            "two players, seven-deuce",
            super::seven_deuce::kernels(false),
        ),
        (
            "two players, seven-deuce in small numbers",
            super::seven_deuce::kernels(true),
        ),
    ];
    texts.extend(more.map(|(name, text)| (name, text.into())));
    Ok(texts)
}

/// Compiles all of [`texts`] into `folder`, for cards of each of `families`
/// and the ones after it. Needs nvrtc, but no card.
pub fn write(folder: &Path, families: &[u32]) -> Result<usize, String> {
    std::fs::create_dir_all(folder).map_err(|err| format!("{}: {err}", folder.display()))?;
    let texts = texts()?;
    for &family in families {
        for (name, text) in &texts {
            let ptx = compile(text, family)
                .map_err(|err| format!("{name}, for compute_{family}: {err}"))?
                .to_src();
            let file = folder.join(file_name(text, family));
            std::fs::write(&file, ptx).map_err(|err| format!("{}: {err}", file.display()))?;
        }
    }
    Ok(families.len() * texts.len())
}

/// Has all of [`texts`] made for the card that is there, so that no solve waits
/// for it. NVIDIA's compiler and the card's driver keep what they made on disk,
/// where every later program of this user finds it. So this belongs into a
/// program of its own (`gto-server --prepare-card`), and nothing stays loaded.
pub fn make_ready() -> Result<(), String> {
    // AMD's driver is tried with a check first (hip/apart.rs), not with this.
    if crate::device::is_amd() {
        return Ok(());
    }
    super::ensure_cuda()?;
    if !available() && !compiler_keeps() {
        return Err("NVIDIA's compiler before 12.9 does not keep what it makes".into());
    }
    let ctx = super::shared_context()?;
    let (major, minor) = ctx.compute_capability().map_err(e)?;
    let arch: &'static str = Box::leak(format!("compute_{major}{minor}").into_boxed_str());
    for (name, text) in texts()? {
        let start = std::time::Instant::now();
        let made = super::KeptModule::new().get(&ctx, arch, &text);
        let how = made.map_or_else(|why| why, |_| "ready".into());
        println!("{name}: {how}, {:.2} s", start.elapsed().as_secs_f64());
    }
    Ok(())
}

/// Whether nvrtc writes what it compiled to disk: from CUDA 12.9 on. Call it
/// only when there is one.
fn compiler_keeps() -> bool {
    let (mut major, mut minor) = (0, 0);
    // SAFETY: out-pointers to two locals.
    unsafe { cudarc::nvrtc::sys::nvrtcVersion(&mut major, &mut minor) };
    (major, minor) >= (12, 9)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_gets_the_newest_file_that_is_not_newer_than_itself() {
        let folder = std::env::temp_dir().join(format!("gtopen-programs-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for family in [50, 61, 75, 120] {
            std::fs::write(folder.join(file_name("a", family)), family.to_string()).unwrap();
        }
        std::fs::write(folder.join(file_name("b", 61)), "b").unwrap();
        std::fs::write(folder.join("compute_80.ptx"), "not ours").unwrap();
        let found = |text: &str, family| find(&folder, text, family);
        assert_eq!(found("a", 37), None);
        assert_eq!(found("a", 52).as_deref(), Some("50"));
        assert_eq!(found("a", 61).as_deref(), Some("61"));
        assert_eq!(found("a", 70).as_deref(), Some("61"));
        assert_eq!(found("a", 80).as_deref(), Some("75"));
        assert_eq!(found("a", 90).as_deref(), Some("75"));
        assert_eq!(found("a", 121).as_deref(), Some("120"));
        assert_eq!(found("b", 120).as_deref(), Some("b"));
        assert_eq!(found("c", 120), None);
        std::fs::write(folder.join(file_name("zeros", 61)), [0; 9]).unwrap();
        assert_eq!(found("zeros", 61), None);
        std::fs::remove_dir_all(&folder).unwrap();
        assert_eq!(found("a", 80), None);
    }

    #[test]
    fn a_program_with_options_of_its_own_is_not_taken_from_the_files() {
        let asked = |options: CompileOptions| family(&options);
        let arch = Some("compute_89");
        assert_eq!(
            asked(CompileOptions {
                arch,
                ..Default::default()
            }),
            Some(89)
        );
        let fmad = Some(false);
        assert_eq!(
            asked(CompileOptions {
                arch,
                fmad,
                ..Default::default()
            }),
            None
        );
        assert_eq!(asked(CompileOptions::default()), None);
    }

    #[test]
    fn a_file_is_found_by_its_text_whatever_ends_its_lines() {
        assert_eq!(file_name("a\nb\n", 86), file_name("a\r\nb\r\n", 86));
        assert_ne!(file_name("a\nb\n", 86), file_name("a\nc\n", 86));
        assert_ne!(file_name("a\nb\n", 86), file_name("a\nb\n", 89));
    }

    /// Every NVIDIA `.cu` file is in [`texts`], or belongs to research builds only.
    /// A new one must be put into one of the two.
    #[test]
    fn no_program_is_forgotten() {
        const RESEARCH: [&str; 13] = [
            "average_opponents",
            "behavioral",
            "continuation_projection",
            "continuation_storage_copy",
            "cv_research",
            "cv_shared",
            "exploration",
            "fixed_history_units",
            "normalized_regret",
            "pair_control",
            "predictive",
            "rank_pipeline",
            "rm_plus",
        ];
        fn files(folder: &Path, into: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    // HIP has AMD-only kernels and self-tests.
                    if entry.file_name() != "hip" {
                        files(&path, into);
                    }
                } else if path.extension().is_some_and(|x| x == "cu") {
                    into.push(path);
                }
            }
        }
        let texts = texts().unwrap();
        let mut all = Vec::new();
        files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut all);
        assert!(all.len() > 12, "{all:?}");
        for path in all {
            let name = path.file_stem().unwrap().to_str().unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            let listed = texts.iter().any(|(_, t)| t.contains(&text));
            assert_ne!(
                listed,
                RESEARCH.contains(&name),
                "{}: put it into texts(), or into this list if only research needs it",
                path.display()
            );
        }
        let mut names: Vec<_> = texts.iter().map(|(_, t)| file_name(t, 0)).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), texts.len(), "a program is listed twice");
    }

    /// NVIDIA's compiler takes every program, for every family a package has.
    #[test]
    #[ignore = "needs nvrtc (no card)"]
    fn nvidias_compiler_takes_every_program() {
        let folder = std::env::temp_dir().join(format!("gtopen-ptx-{}", std::process::id()));
        let made = write(&folder, &[50, 75]).unwrap();
        assert_eq!(made, 2 * texts().unwrap().len());
        for (name, text) in texts().unwrap() {
            let ptx = find(&folder, &text, 89).unwrap();
            assert!(ptx.contains(".target sm_75"), "{name}: {}", &ptx[..300]);
            let kernels = text.matches("extern \"C\" __global__ ").count();
            // (one text leaves some of its kernels out: `packed_sides`)
            let made = ptx.matches(".visible .entry ").count();
            assert!((1..=kernels).contains(&made), "{name}: {made} of {kernels}");
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
