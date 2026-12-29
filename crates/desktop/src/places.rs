//! Which folders the installed app uses.

use std::path::{Path, PathBuf};

pub struct Places {
    /// What the installer put there: `web/`, `cache/` and `CHANGELOG.md`.
    /// An update replaces it, so nothing of the user's goes here.
    pub files: PathBuf,
    /// The server program.
    pub server: PathBuf,
    /// The user's own folder: `saves/` and `logs/`. Updates and removing the
    /// app leave it alone.
    pub data: PathBuf,
}

impl Places {
    pub fn find() -> Result<Places, String> {
        let program = std::env::current_exe().map_err(|e| e.to_string())?;
        let folder = program
            .parent()
            .ok_or("GTOpen does not know its own folder")?;
        Ok(Places {
            files: files_beside(folder),
            server: folder.join(server_name(fast_processor())),
            data: data_folder(|name| std::env::var_os(name).map(PathBuf::from))
                .ok_or("GTOpen found no folder of yours to keep saves in")?,
        })
    }

    pub fn saves(&self) -> PathBuf {
        self.data.join("saves")
    }

    pub fn log(&self) -> PathBuf {
        self.data.join("logs").join("gtopen.log")
    }
}

/// On a Mac the program is in `GTOpen.app/Contents/MacOS` and its files are in
/// `Contents/Resources`; on Windows they share a folder.
fn files_beside(folder: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        folder.join("../Resources")
    } else {
        folder.to_path_buf()
    }
}

/// `GTOPEN_DATA` is for tests: it keeps them out of the user's own saves.
fn data_folder(variable: impl Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    if let Some(folder) = variable("GTOPEN_DATA") {
        return Some(folder);
    }
    if cfg!(target_os = "macos") {
        Some(variable("HOME")?.join("Library/Application Support/GTOpen"))
    } else {
        Some(variable("LOCALAPPDATA")?.join("GTOpen"))
    }
}

/// The Windows installer brings the server twice: built for processors of about
/// 2015 and later, whose solves are faster, and for every 64-bit processor.
fn server_name(fast: bool) -> &'static str {
    match (cfg!(windows), fast) {
        (true, true) => "gto-server.exe",
        (true, false) => "gto-server-old-processors.exe",
        (false, _) => "gto-server",
    }
}

/// Whether this processor has all that `target-cpu=x86-64-v3` uses.
fn fast_processor() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::is_x86_feature_detected!("avx2")
        && std::is_x86_feature_detected!("bmi1")
        && std::is_x86_feature_detected!("bmi2")
        && std::is_x86_feature_detected!("f16c")
        && std::is_x86_feature_detected!("fma")
        && std::is_x86_feature_detected!("lzcnt")
        && std::is_x86_feature_detected!("movbe");
    #[cfg(not(target_arch = "x86_64"))]
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_go_to_the_users_own_folder() {
        let home = |name: &str| match name {
            "HOME" | "LOCALAPPDATA" => Some(PathBuf::from("home")),
            _ => None,
        };
        let data = data_folder(home).unwrap();
        assert!(data.starts_with("home") && data.ends_with("GTOpen"));
        let test = |name: &str| (name == "GTOPEN_DATA").then(|| PathBuf::from("elsewhere"));
        assert_eq!(data_folder(test).unwrap(), Path::new("elsewhere"));
        assert_eq!(data_folder(|_| None), None);
    }
}
