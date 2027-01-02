//! Make the numbers that price pots of three from the exact table (`three_way/squeeze.rs` and
//! `three_way/blocked.rs`), which lies in `cache/`. With `--count` count that table first, over
//! every deal and board: a quarter of an hour of processor time.
//!
//!     cargo run --release -p solver --example build_three_way_table [-- --count]
//!
//! Says which of the files it changed.
use solver::preflop::three_way::{
    blocked::cut,
    squeeze::squeeze,
    table::{ExactTable, EXACT_PATH},
};

const SHORT_PATH: &str = "crates/solver/src/preflop/three_way/short.bin";
const BLOCKED_PATH: &str = "crates/solver/src/preflop/three_way/blocked.bin";

fn store(path: &str, bytes: Vec<u8>) {
    if std::fs::read(path).is_ok_and(|stored| stored == bytes) {
        println!("{path} holds the same numbers");
        return;
    }
    std::fs::write(path, bytes).expect(path);
    println!("{path} written");
}

fn main() {
    let table = if std::env::args().any(|arg| arg == "--count") {
        let start = std::time::Instant::now();
        let table = ExactTable::counted();
        println!("counted in {:.0} s", start.elapsed().as_secs_f64());
        store(EXACT_PATH, table.file());
        table
    } else {
        let stored = std::fs::read(EXACT_PATH).expect(EXACT_PATH);
        ExactTable::from_file(&stored).expect("the exact table (--count makes it again)")
    };
    store(SHORT_PATH, squeeze(&table));
    store(BLOCKED_PATH, cut(&table));
}
