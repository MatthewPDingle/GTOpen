//! The server program, for as long as the app is open.

use std::{
    fs::{self, File},
    net::{Ipv4Addr, TcpListener, TcpStream},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

use crate::places::Places;

/// The usual address of GTOpen. The browser keeps what the page remembers by
/// address, so a later one is used only while something else has this.
const PORT: u16 = 3737;

/// A cold start reads a few small files; the rest of the time is for a virus
/// scanner that looks at the new program first.
const PATIENCE: Duration = Duration::from_secs(90);

pub struct Server {
    program: Child,
    port: u16,
}

impl Server {
    /// Starts the server and waits until the page can be opened.
    pub fn start(places: &Places) -> Result<Server, String> {
        fs::create_dir_all(places.saves())
            .map_err(|e| format!("{} cannot be made: {e}", places.saves().display()))?;
        let port = free_port(PORT).ok_or("GTOpen found no free address on this computer")?;
        let log = new_log(places)?;
        let copy = log.try_clone().map_err(|e| e.to_string())?;
        let mut command = Command::new(&places.server);
        command
            .current_dir(&places.data)
            .env("GTOPEN_FILES", &places.files)
            .env("PORT", port.to_string())
            // the server ends when this pipe closes, however this program ends
            .stdin(Stdio::piped())
            .stdout(log)
            .stderr(copy);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        }
        let program = command
            .spawn()
            .map_err(|e| format!("{} does not start: {e}", places.server.display()))?;
        let mut server = Server { program, port };
        let start = Instant::now();
        // (with a time limit: Windows takes two seconds over a refusal)
        let (address, wait) = (
            (Ipv4Addr::LOCALHOST, port).into(),
            Duration::from_millis(250),
        );
        while TcpStream::connect_timeout(&address, wait).is_err() {
            if server.ended() || start.elapsed() > PATIENCE {
                return Err("GTOpen's solver did not start".into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        Ok(server)
    }

    pub fn address(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Whether the server is gone, though nobody quit the app.
    pub fn ended(&mut self) -> bool {
        !matches!(self.program.try_wait(), Ok(None))
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        drop(self.program.stdin.take());
        let start = Instant::now();
        while !self.ended() {
            if start.elapsed() > Duration::from_secs(3) {
                self.program.kill().ok();
                self.program.wait().ok();
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn free_port(first: u16) -> Option<u16> {
    (first..first + 20).find(|&port| TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok())
}

/// A log for this run. The one before it is kept: after a crash GTOpen is
/// started again first, and only then does someone ask what happened.
fn new_log(places: &Places) -> Result<File, String> {
    let path = places.log();
    let words = |e: std::io::Error| format!("{} cannot be written: {e}", path.display());
    fs::create_dir_all(places.data.join("logs")).map_err(words)?;
    fs::rename(&path, path.with_extension("previous.log")).ok();
    File::create(&path).map_err(words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_address_is_passed_over() {
        let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = taken.local_addr().unwrap().port();
        if port < u16::MAX - 20 {
            assert!(free_port(port).unwrap() > port);
        }
    }

    #[test]
    fn the_log_of_the_run_before_is_kept() {
        let data = std::env::temp_dir().join(format!("gtopen-desktop-{}", std::process::id()));
        let places = Places {
            files: data.clone(),
            server: data.clone(),
            data: data.clone(),
        };
        for text in ["first", "second", "third"] {
            new_log(&places).unwrap();
            fs::write(places.log(), text).unwrap();
        }
        let before = places.log().with_extension("previous.log");
        assert_eq!(fs::read_to_string(places.log()).unwrap(), "third");
        assert_eq!(fs::read_to_string(before).unwrap(), "second");
        fs::remove_dir_all(&data).unwrap();
    }
}
