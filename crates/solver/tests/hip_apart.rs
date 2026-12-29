//! When AMD's libraries crash, a second program does and this one goes on
//! (`hip::apart`). It has a `main` of its own because it is both, and because
//! the libraries are loaded once in a program: every case below is a new one.
//! Without an AMD card it says so and passes.

use std::{fs, path::Path, process::Command};

use solver::hip::apart;

const WORD: &str = "--try-amd-card";

/// What the first program finds out, printed, with notes in this file.
const NOTES: &str = "APART_NOTES";
/// The second program crashes.
const CRASH: &str = "APART_CRASH";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|word| word == WORD) {
        if std::env::var_os(CRASH).is_some() {
            std::process::abort();
        }
        apart::run(args.into_iter().skip(1));
    }
    if let Some(notes) = std::env::var_os(NOTES) {
        apart::try_first(WORD, notes.into());
        println!("card: {}", solver::device::amd_card().is_some());
        println!("refused: {:?}", solver::device::refused());
        println!("trouble: {:?}", solver::device::trouble());
        return;
    }
    // (cargo's words for its own tests)
    let other = |arg: &String| arg == "--ignored" || arg == "--list";
    if args.iter().any(other) {
        return;
    }
    if solver::device::amd_card().is_none() {
        println!("SKIPPED: no AMD card (or no driver for one) on this computer");
        return;
    }

    let folder = std::env::temp_dir().join(format!("gtopen-apart-test-{}", std::process::id()));
    let notes = folder.join("tried.txt");
    let good = "card: true\nrefused: None\ntrouble: None\n";
    assert_eq!(first_program(&notes, false).0, good);
    let noted = fs::read_to_string(&notes).unwrap();
    assert!(noted.ends_with("\ntried: look 0 1\n"), "{noted}");
    // nothing is new any more, so there is no second program to crash
    assert_eq!(first_program(&notes, true).0, good);

    fs::write(&notes, noted.replace("look 0 1", "look")).unwrap();
    let (said, _) = first_program(&notes, true);
    assert!(said.starts_with("card: true\n"), "{said}");
    let why = |what: &str| format!("\n{what}: Some(\"AMD's graphics driver crashed (");
    assert!(said.contains(&why("refused")), "{said}");
    assert!(said.contains(&why("trouble")), "{said}");

    // another version of any of the files, and everything is new: it crashes
    // before anybody sees a card, and the reason is not lost
    fs::write(&notes, format!("other 1 1\n{noted}")).unwrap();
    let (said, log) = first_program(&notes, true);
    assert!(
        log.contains("AMD card: AMD's graphics driver crashed"),
        "{log}"
    );
    assert!(said.starts_with("card: false\n"), "{said}");
    assert!(said.contains(&why("refused")), "{said}");
    assert!(said.contains(&why("trouble")), "{said}");
    let noted = fs::read_to_string(&notes).unwrap();
    assert!(noted.ends_with("\ntried: \n"), "{noted}");

    fs::remove_dir_all(&folder).unwrap();
    println!("a crash of AMD's libraries stays in the second program: ok");
}

/// What the first program says of the card, and what it logs. It has to come to
/// its end.
fn first_program(notes: &Path, crash: bool) -> (String, String) {
    let mut program = Command::new(std::env::current_exe().unwrap());
    program.env(NOTES, notes);
    if crash {
        program.env(CRASH, "1");
    }
    let end = program.output().unwrap();
    let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    let (said, log) = (text(&end.stdout), text(&end.stderr));
    assert!(end.status.success(), "{said}{log}");
    (said, log)
}
