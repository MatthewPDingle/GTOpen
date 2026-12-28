//! What this program holds itself, on a Mac. Alone in its file: the tests of a
//! file run in one program, and others would take memory meanwhile.
#![cfg(target_os = "macos")]

use solver::sysmem::{avail_mem_beside_mb, avail_mem_mb};
use std::time::Duration;

/// What it can have in all, less what it can have beside what it holds.
fn held_mb() -> f64 {
    avail_mem_mb().unwrap() - avail_mem_beside_mb().unwrap()
}

/// (Given a moment: macOS works its numbers out about once a second.)
fn soon(what: &str, right: impl Fn(f64) -> bool) {
    for _ in 0..50 {
        if right(held_mb()) {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("{what}: {} MB held", held_mb());
}

#[test]
fn a_gigabyte_counts_from_when_it_is_written_to_until_it_is_given_back() {
    const GB: usize = 1 << 30;
    let start = held_mb();
    // SAFETY: a gigabyte of this test's own, nobody else has it.
    let solve = unsafe {
        let (open, own) = (
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_PRIVATE | libc::MAP_ANON,
        );
        let at = libc::mmap(std::ptr::null_mut(), GB, open, own, -1, 0);
        assert_ne!(at, libc::MAP_FAILED);
        std::slice::from_raw_parts_mut(at.cast::<u8>(), GB)
    };
    soon("asked for", |mb| mb < start + 100.0);
    solve.fill(1);
    soon("written to", |mb| (mb - start - 1024.0).abs() < 100.0);
    // The way the allocator does it: macOS takes the pages when it needs them,
    // and has them as this program's until then (its resident size).
    // SAFETY: nobody reads them again.
    let given = unsafe { libc::madvise(solve.as_mut_ptr().cast(), GB, libc::MADV_FREE_REUSABLE) };
    assert_eq!(given, 0);
    // (macOS does not note that for an Intel program on an Apple silicon Mac)
    if cfg!(target_arch = "aarch64") {
        soon("given back", |mb| mb < start + 100.0);
    }
    // SAFETY: nothing points there any more.
    unsafe { libc::munmap(solve.as_mut_ptr().cast(), GB) };
    soon("gone", |mb| mb < start + 100.0);
}
