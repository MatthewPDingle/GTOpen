//! An AMD card tried in a second program first.
//!
//! AMD's libraries can end the program that calls them. The compiler of one
//! driver did (`Compiler::new_numbers`), and what a user had not saved would
//! have gone with it. So a program with something to lose names itself here
//! ([`try_first`]). From then on a second run of it ([`run`]) does everything
//! first that is new, the loading of the libraries included. What that one did
//! not live through is left alone, and the processor solves.
//!
//! What went well is noted in a file, so this happens once for every driver and
//! every GTOpen, not at every start.

use std::{
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        mpsc::{channel, RecvTimeoutError},
        Mutex, OnceLock,
    },
    time::{Duration, Instant, UNIX_EPOCH},
};

use super::{
    card,
    check::{self, Kernels},
    library,
};

/// The second program's tasks: this one, to find the libraries and the card, and
/// the numbers of the sets of kernels.
const LOOK: &str = "look";

/// What it says after each task, with the task behind.
const DONE: &str = "tried: ";

/// For all its tasks. The compiler alone takes a slow computer a minute or two.
const LONGEST: Duration = Duration::from_secs(300);

struct Second {
    word: &'static str,
    notes: PathBuf,
}

static SECOND: OnceLock<Second> = OnceLock::new();

/// Have a second run of this program try everything first. It is started with
/// `word` and its tasks, and its `main` has to hand those to [`run`]. `notes`:
/// the file for what went well.
pub fn try_first(word: &'static str, notes: PathBuf) {
    SECOND.get_or_init(|| Second { word, notes });
}

/// What a second run does, and then it ends.
pub fn run(tasks: impl Iterator<Item = String>) -> ! {
    no_message_box();
    // (nobody may be left to end it when the driver hangs)
    std::thread::spawn(|| {
        std::thread::sleep(LONGEST);
        std::process::exit(1);
    });
    for task in tasks {
        let set = task.parse().ok().and_then(|n: usize| Kernels::ALL.get(n));
        match set {
            // (what it finds does not matter: the first program looks itself)
            Some(&kernels) => drop(check::passed(kernels)),
            None => look(),
        }
        println!("{DONE}{task}");
    }
    std::process::exit(0)
}

/// What a program asks before its first solve.
fn look() {
    let _ = card::compiler().map(|compiler| compiler.new_numbers());
    let _ = card::card().and_then(card::memory);
    let _ = super::left_now();
}

/// Whether AMD's libraries may be loaded.
pub(super) fn may_look() -> Result<(), String> {
    // On Windows they are files at known places: without one there is nothing
    // to try. (On Linux the system finds them by name.)
    if cfg!(windows) && library::files().is_empty() {
        return Ok(());
    }
    tried(&[LOOK.to_string()]).map_err(|(_, why)| why)
}

/// Whether the check of these sets may run in here. If not, the set the second
/// program did not get through, and why in words.
pub(super) fn may_check(sets: &[Kernels]) -> Result<(), (Kernels, String)> {
    let tasks: Vec<String> = sets.iter().map(|&set| (set as usize).to_string()).collect();
    tried(&tasks).map_err(|(at, why)| (sets[at], why))
}

/// Have the second program do what nothing is noted of yet. The error: which of
/// them it did not get through, and why.
fn tried(tasks: &[String]) -> Result<(), (usize, String)> {
    let Some(second) = SECOND.get() else {
        return Ok(());
    };
    /// What went well, for a computer where the notes cannot be written.
    static WELL: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut well = WELL.lock().unwrap_or_else(|p| p.into_inner());
    let about = about();
    for task in second.noted(&about) {
        if !well.contains(&task) {
            well.push(task);
        }
    }
    let new: Vec<&String> = tasks.iter().filter(|task| !well.contains(task)).collect();
    if new.is_empty() {
        return Ok(());
    }
    let program = std::env::current_exe().unwrap_or_default();
    let (done, trouble) = second.run(&program, &new);
    well.extend(new[..done].iter().map(|task| task.to_string()));
    second.note(&about, &well);
    let Some(why) = trouble else {
        return Ok(());
    };
    eprintln!("AMD card: {why}");
    let at = tasks.iter().position(|task| task == new[done]);
    Err((at.expect("one of them"), why))
}

/// What the notes hold good for: this very program and AMD's files.
fn about() -> String {
    let files = std::env::current_exe().into_iter().chain(library::files());
    files
        .filter_map(|path| {
            let file = fs::metadata(&path).ok()?;
            let changed = file.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            let name = path.file_name()?.to_string_lossy().into_owned();
            Some(format!("{name} {} {}\n", file.len(), changed.as_secs()))
        })
        .collect()
}

impl Second {
    /// The tasks that went well with these files.
    fn noted(&self, about: &str) -> Vec<String> {
        let notes = fs::read_to_string(&self.notes).unwrap_or_default();
        let tasks = notes.strip_prefix(about).and_then(|t| t.strip_prefix(DONE));
        let tasks = tasks.unwrap_or_default().split_whitespace();
        tasks.map(str::to_string).collect()
    }

    fn note(&self, about: &str, well: &[String]) {
        // (without the notes it tries again after the next start)
        if let Some(folder) = self.notes.parent() {
            let _ = fs::create_dir_all(folder);
        }
        let _ = fs::write(&self.notes, format!("{about}{DONE}{}\n", well.join(" ")));
    }

    /// How many of the tasks went well in `program`, and in words what stopped
    /// it before the end.
    fn run(&self, program: &Path, tasks: &[&String]) -> (usize, Option<String>) {
        let mut second = Command::new(program);
        second.arg(self.word).args(tasks);
        second.stdin(Stdio::null()).stdout(Stdio::piped());
        #[cfg(windows)]
        {
            // CREATE_NO_WINDOW
            std::os::windows::process::CommandExt::creation_flags(&mut second, 0x0800_0000);
        }
        // Nothing was tried without it, so nothing went well: the next start of
        // GTOpen tries again.
        let mut second = match second.spawn() {
            Ok(second) => second,
            Err(e) => {
                let why = format!(
                    "GTOpen could not try the AMD card safely first ({e}), so the card is not \
                     used. Stop GTOpen and start it again; an antivirus program may be in the way"
                );
                return (0, Some(why));
            }
        };
        let out = second.stdout.take().expect("piped");
        let (tell, heard) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(out).split(b'\n').map_while(Result::ok) {
                let line = String::from_utf8_lossy(&line);
                // (the engines' own lines are in the way)
                if let Some(task) = line.trim_end().strip_prefix(DONE) {
                    let _ = tell.send(task.to_string());
                }
            }
        });
        let until = Instant::now() + LONGEST;
        let mut done = 0;
        let trouble = loop {
            if done == tasks.len() {
                break None;
            }
            match heard.recv_timeout(until.saturating_duration_since(Instant::now())) {
                Ok(task) => done += (task == *tasks[done]) as usize,
                Err(RecvTimeoutError::Timeout) => break Some("did not answer".to_string()),
                Err(RecvTimeoutError::Disconnected) => {
                    let how = ended(&mut second).unwrap_or_else(|| "no word why".into());
                    break Some(format!("crashed ({how})"));
                }
            }
        };
        if ended(&mut second).is_none() {
            let _ = second.kill();
            // (so that nothing of it stays behind, if it can be ended)
            ended(&mut second);
        }
        let why = |what| {
            format!(
                "AMD's graphics driver {what} when GTOpen tried the card, so the card is not used. \
                 A newer driver may help: install it from AMD's website, then stop GTOpen and start \
                 it again"
            )
        };
        (done, trouble.map(why))
    }
}

/// How a program ended, if it does within some seconds.
fn ended(program: &mut Child) -> Option<String> {
    for _ in 0..250 {
        if let Ok(Some(status)) = program.try_wait() {
            return Some(status.to_string());
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

/// Windows shows none when this program crashes.
fn no_message_box() {
    #[cfg(windows)]
    {
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn SetErrorMode(mode: u32) -> u32;
        }
        // SAFETY: plain call. SEM_FAILCRITICALERRORS and SEM_NOGPFAULTERRORBOX
        unsafe { SetErrorMode(1 | 2) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_hold_good_for_the_same_files_only() {
        let folder = std::env::temp_dir().join(format!("gtopen-apart-{}", std::process::id()));
        let second = Second {
            word: "",
            notes: folder.join("cache").join("tried.txt"),
        };
        let files = "gto-server.exe 1000 17\namdhip64_7.dll 2000 18\n";
        assert!(second.noted(files).is_empty());
        let well = ["look".to_string(), "0".into(), "10".into()];
        second.note(files, &well);
        assert_eq!(second.noted(files), well);
        for other in [
            "gto-server.exe 1000 17\namdhip64_7.dll 2000 19\n",
            "gto-server.exe 1000 17\n",
            "",
        ] {
            assert!(second.noted(other).is_empty(), "{other}");
        }
        fs::remove_dir_all(&folder).unwrap();
        assert!(about().contains(' '), "this program is a file");
    }

    #[test]
    fn a_second_program_that_does_not_start_has_tried_nothing() {
        let second = Second {
            word: "",
            notes: PathBuf::new(),
        };
        let tasks = [LOOK.to_string(), "0".into()];
        let tasks: Vec<&String> = tasks.iter().collect();
        let (done, why) = second.run(Path::new("/no/such/program"), &tasks);
        assert_eq!(done, 0);
        assert!(why.unwrap().contains("could not try the AMD card"));
    }

    #[test]
    fn a_set_is_known_by_its_number() {
        for (n, &set) in Kernels::ALL.iter().enumerate() {
            assert_eq!(set as usize, n);
        }
    }
}
