//! A GTOpen server of a test's own, for the three-player calls: the spot is
//! one per program. It runs in a folder of its own, so its saves touch
//! nobody's.

use std::{
    io::{Read, Write},
    net::{TcpListener, TcpStream},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicU32, Ordering},
        Mutex, PoisonError,
    },
    time::Duration,
};

use serde_json::{json, Value};

pub struct Server {
    child: Child,
    port: u16,
    pub dir: PathBuf,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A port of a server's own: another one for each server of this program, and
/// below those the system gives to connections and to whoever asks for "any".
/// One of these can be taken by somebody else before the server has it, and the
/// test then talks to a server that is not its own.
fn free_port() -> u16 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let first = std::process::id().wrapping_mul(16);
    loop {
        let n = first.wrapping_add(NEXT.fetch_add(1, Ordering::Relaxed));
        let port = 20_000 + (n % 12_000) as u16;
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

/// Held while a port is looked for and its server started: the tests of one
/// program run at the same time. A server started just when another test has a
/// port open to look at it can inherit it on a Mac, and keeps it. Calls to that
/// port then find nobody, and end in a reset when that server is gone.
static STARTING: Mutex<()> = Mutex::new(());

impl Server {
    /// `name` tells the folders of the test programs apart.
    #[allow(dead_code)] // a test program may start its own way
    pub fn start(name: &str) -> Server {
        Server::start_with(name, &[])
    }

    /// With settings of its own. Two servers of one name share their folder.
    pub fn start_with(name: &str, settings: &[(&str, &str)]) -> Server {
        let starting = STARTING.lock().unwrap_or_else(PoisonError::into_inner);
        let port = free_port();
        let dir = std::env::temp_dir().join(format!("gtopen-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let child = Command::new(env!("CARGO_BIN_EXE_gto-server"))
            .current_dir(&dir)
            .env("PORT", port.to_string())
            .env("SOLVER_GPU", "0")
            .env_remove("GTOPEN_HOST")
            .envs(settings.iter().copied())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        drop(starting);
        let server = Server { child, port, dir };
        for _ in 0..600 {
            if TcpStream::connect(("127.0.0.1", port)).is_ok() {
                return server;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the server did not start");
    }

    /// `path` is one of the three-player calls, or a whole path ("/api/...").
    fn call(&self, method: &str, path: &str, body: &Value) -> (u16, String) {
        let path = match path.strip_prefix('/') {
            Some(whole) => whole.to_string(),
            None => format!("api/mw/{path}"),
        };
        // No body where there is nothing to say, and all of it in one piece:
        // a call that reads no body may close before a late one arrives, and
        // the connection is then reset with the reply still on its way.
        let body = match body {
            Value::Null => String::new(),
            body => body.to_string(),
        };
        let request = format!(
            "{method} /{path} HTTP/1.0\r\nHost: localhost\r\n\
             Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut s = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        s.write_all(request.as_bytes()).unwrap();
        let mut reply = String::new();
        s.read_to_string(&mut reply)
            .unwrap_or_else(|e| panic!("{path} {body}: {e}, after {reply:?}"));
        let (head, body) = reply.split_once("\r\n\r\n").unwrap();
        let code = head.split(' ').nth(1).unwrap().parse().unwrap();
        (code, body.to_string())
    }

    pub fn post(&self, path: &str, body: Value) -> Value {
        let (code, reply) = self.call("POST", path, &body);
        assert_eq!(code, 200, "{path} {body}: {reply}");
        serde_json::from_str(&reply).unwrap()
    }

    /// Nothing when the server refuses.
    #[allow(dead_code)] // not every test program asks what may be refused
    pub fn try_post(&self, path: &str, body: Value) -> Option<Value> {
        let (code, reply) = self.call("POST", path, &body);
        (code == 200).then(|| serde_json::from_str(&reply).unwrap())
    }

    #[allow(dead_code)] // not every test program asks for what is refused
    pub fn refused(&self, path: &str, body: Value) -> (u16, String) {
        let (code, reply) = self.call("POST", path, &body);
        assert_ne!(code, 200, "{path} {body}: {reply}");
        (code, reply)
    }

    pub fn get(&self, path: &str) -> Value {
        let (code, reply) = self.call("GET", path, &Value::Null);
        assert_eq!(code, 200, "{path}: {reply}");
        serde_json::from_str(&reply).unwrap()
    }

    /// Solve and wait for the end.
    #[allow(dead_code)] // not every test program solves
    pub fn solve(&self, engine: &str) -> Value {
        let req = json!({"max_iterations": 300, "target_exploit_pct": 0.5, "engine": engine});
        self.post("solve", req);
        loop {
            let st = self.get("status");
            if st["state"] != "running" {
                return st;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

/// How often the player to act takes each action with every hand.
#[allow(dead_code)] // not every test program looks at a decision
pub fn strategy(node: &Value) -> Vec<Vec<f64>> {
    let p = node["player"].as_u64().unwrap() as usize;
    let hands = node["players"][p]["hands"].as_array().unwrap();
    let row = |h: &Value| serde_json::from_value(h["strategy"].clone()).unwrap();
    hands.iter().map(row).collect()
}
