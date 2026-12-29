//! Available system memory, cross-platform. The solver arenas are sized
//! against this so a laptop refuses a workstation-sized spot instead of
//! thrashing into OOM.

/// RAM in MB for a solve that takes the place of the open one. Linux
/// (MemAvailable) and Windows (ullAvailPhys): what is free now. A Mac: what this
/// program can have in all, so what it holds itself is in the number. None on
/// platforms without a probe.
pub fn avail_mem_mb() -> Option<f64> {
    imp::avail_mem_mb()
}

/// RAM in MB on top of everything this program holds: for a report that runs
/// while a spot is open, say.
pub fn avail_mem_beside_mb() -> Option<f64> {
    imp::avail_mem_beside_mb()
}

/// What `avail_mem_mb` gains (MB) when this program gives back `mb` of its
/// memory: nothing on a Mac, where it counts them already.
pub fn gained_mb(mb: f64) -> f64 {
    if cfg!(target_os = "macos") {
        0.0
    } else {
        mb
    }
}

#[cfg(target_os = "linux")]
mod imp {
    pub use avail_mem_mb as avail_mem_beside_mb;

    pub fn avail_mem_mb() -> Option<f64> {
        let s = std::fs::read_to_string("/proc/meminfo").ok()?;
        s.lines()
            .find(|l| l.starts_with("MemAvailable:"))
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|kb| kb.parse::<f64>().ok())
            .map(|kb| kb / 1024.0)
    }
}

#[cfg(windows)]
mod imp {
    pub use avail_mem_mb as avail_mem_beside_mb;

    // GlobalMemoryStatusEx from kernel32 — declared here to avoid pulling in
    // the windows-sys crate for one call.
    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(buf: *mut MemoryStatusEx) -> i32;
    }

    pub fn avail_mem_mb() -> Option<f64> {
        let mut st = MemoryStatusEx {
            length: std::mem::size_of::<MemoryStatusEx>() as u32,
            memory_load: 0,
            total_phys: 0,
            avail_phys: 0,
            total_page_file: 0,
            avail_page_file: 0,
            total_virtual: 0,
            avail_virtual: 0,
            avail_extended_virtual: 0,
        };
        // SAFETY: `st` is a correctly sized, initialised MEMORYSTATUSEX.
        let ok = unsafe { GlobalMemoryStatusEx(&mut st) };
        (ok != 0).then(|| st.avail_phys as f64 / (1024.0 * 1024.0))
    }
}

#[cfg(target_os = "macos")]
mod imp {
    /// A Mac's memory in MB, by what macOS does with it.
    #[derive(Clone, Copy)]
    pub(super) struct Memory {
        pub total: f64,
        /// Free, a copy of a file, or given up by its program: macOS hands
        /// these out as they are. (Activity Monitor: all but "Memory Used".)
        pub idle: f64,
        /// All that is not held for good, that is wired or squeezed already.
        pub loose: f64,
        /// What this program holds itself.
        pub held: f64,
    }

    impl Memory {
        /// What this program can have in all. Most of a Mac is always in use by
        /// something, and macOS squeezes what lies unused in other programs when
        /// one asks for more. So five eighths of the machine can be had, unless
        /// they are held for good. (With 8 GB that is a Preflop Lab game of 2 GB,
        /// what every Mac could take before it was asked.)
        pub fn in_all(&self) -> f64 {
            let squeezed = self.loose.min(self.total * 0.625);
            squeezed.max(self.idle + self.held)
        }

        pub fn beside(&self) -> f64 {
            (self.in_all() - self.held).max(0.0)
        }
    }

    unsafe extern "C" {
        /// Bytes in a page as macOS counts them. A program built for Intel
        /// processors has smaller ones of its own on an Apple silicon Mac.
        safe static vm_kernel_page_size: libc::vm_size_t;
    }

    #[allow(deprecated)] // the libc crate points to `mach2` for one call
    pub(super) fn memory() -> Option<Memory> {
        let mb = |bytes: f64| bytes / (1024.0 * 1024.0);
        // SAFETY: plain counters are written into `stats` (`count` words at
        // most) and into `own`; the rest only asks for a number.
        unsafe {
            let mut stats: libc::vm_statistics64 = std::mem::zeroed();
            let mut count = libc::HOST_VM_INFO64_COUNT;
            let got = libc::host_statistics64(
                libc::mach_host_self(),
                libc::HOST_VM_INFO64,
                (&raw mut stats).cast(),
                &mut count,
            );
            let mut own: libc::rusage_info_v0 = std::mem::zeroed();
            let me =
                libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V0, (&raw mut own).cast());
            let total = libc::sysconf(libc::_SC_PHYS_PAGES);
            if got != libc::KERN_SUCCESS || me != 0 || total <= 0 {
                return None;
            }
            let pages = |count: u32| mb(f64::from(count) * vm_kernel_page_size as f64);
            Some(Memory {
                total: mb(total as f64 * libc::sysconf(libc::_SC_PAGESIZE) as f64),
                // (pages read ahead of their use are among the free ones and
                // among the files' ones)
                idle: pages(stats.free_count) - pages(stats.speculative_count)
                    + pages(stats.external_page_count)
                    + pages(stats.purgeable_count),
                loose: pages(stats.free_count)
                    + pages(stats.active_count)
                    + pages(stats.inactive_count),
                held: mb(own.ri_phys_footprint as f64),
            })
        }
    }

    pub fn avail_mem_mb() -> Option<f64> {
        memory().map(|m| m.in_all())
    }

    pub fn avail_mem_beside_mb() -> Option<f64> {
        memory().map(|m| m.beside())
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod imp {
    pub use avail_mem_mb as avail_mem_beside_mb;

    pub fn avail_mem_mb() -> Option<f64> {
        None
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos", windows)))]
mod tests {
    use super::*;

    /// A number a computer could have.
    #[test]
    fn available_memory_is_read() {
        for mb in [avail_mem_mb(), avail_mem_beside_mb()] {
            let mb = mb.expect("no available memory read");
            assert!(mb > 50.0 && mb < 64e6, "{mb} MB");
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
mod mac_tests {
    use super::imp::{memory, Memory};

    /// The same as `vm_stat` says, also in a program built for Intel processors
    /// on an Apple silicon Mac. (Within an eighth of the machine: the numbers
    /// move all the time, and macOS works them out about once a second.)
    #[test]
    fn a_mac_is_read_as_vm_stat_reads_it() {
        let said = std::process::Command::new("/usr/bin/vm_stat")
            .output()
            .unwrap();
        let now = memory().unwrap();
        let said = String::from_utf8(said.stdout).unwrap();
        let number = |line: &str| -> f64 {
            let digits: String = line.chars().filter(char::is_ascii_digit).collect();
            digits.parse().unwrap()
        };
        let page = number(said.lines().next().unwrap()) / (1024.0 * 1024.0);
        let of = |kind: &str| page * number(said.lines().find(|l| l.starts_with(kind)).unwrap());
        // ("Pages free" are without those read ahead)
        let idle = of("Pages free") + of("File-backed pages") + of("Pages purgeable");
        let loose =
            of("Pages free") + of("Pages speculative") + of("Pages active") + of("Pages inactive");
        for (what, mine, theirs) in [("idle", now.idle, idle), ("loose", now.loose, loose)] {
            let off = (mine - theirs).abs();
            assert!(off < now.total / 8.0, "{what}: {mine} MB, vm_stat {theirs}");
        }
        assert!(now.idle < now.loose && now.loose < now.total);
    }

    const GB: f64 = 1024.0;

    fn mac(total: f64, idle: f64, loose: f64, held: f64) -> Memory {
        Memory {
            total: total * GB,
            idle: idle * GB,
            loose: loose * GB,
            held: held * GB,
        }
    }

    /// Macs of 8, 16 and 64 GB.
    #[test]
    fn a_small_mac_that_is_in_use_still_solves() {
        assert_eq!(mac(8.0, 1.5, 5.5, 0.0).in_all(), 5.0 * GB);
        // little is left that macOS could squeeze
        assert_eq!(mac(8.0, 0.5, 3.0, 0.0).in_all(), 3.0 * GB);
        assert_eq!(mac(16.0, 12.0, 14.0, 0.0).in_all(), 12.0 * GB);
        assert_eq!(mac(64.0, 45.0, 55.0, 0.0).in_all(), 45.0 * GB);
        assert_eq!(mac(64.0, 10.0, 55.0, 0.0).in_all(), 40.0 * GB);
    }

    /// 3 GB more in a solve: they were idle, now this program holds them. What
    /// it can have in all stays, and there is that much less beside them.
    #[test]
    fn what_this_program_holds_counts_once() {
        for (before, solved) in [
            (mac(16.0, 12.0, 14.0, 0.5), mac(16.0, 9.0, 14.0, 3.5)),
            (mac(16.0, 6.0, 13.0, 0.5), mac(16.0, 3.0, 13.0, 3.5)),
            (mac(8.0, 1.0, 5.5, 0.5), mac(8.0, 0.2, 5.5, 3.5)),
        ] {
            assert_eq!(before.in_all(), solved.in_all());
            assert_eq!(before.beside() - solved.beside(), 3.0 * GB);
        }
        // squeezed itself, it holds more than macOS has loose
        assert_eq!(mac(8.0, 0.5, 3.0, 4.0).beside(), 0.5 * GB);
        assert_eq!(mac(8.0, 0.0, 3.0, 4.0).beside(), 0.0);
    }
}
