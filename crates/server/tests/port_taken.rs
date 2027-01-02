//! GTOpen started while its port is in use, most often by itself.

use std::{net::TcpListener, process::Command};

#[test]
fn a_second_start_says_where_the_first_one_is() {
    let taken = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    let dir = std::env::temp_dir().join(format!("gtopen-port-taken-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_gto-server"))
        .current_dir(&dir)
        .env("PORT", port.to_string())
        .env("SOLVER_GPU", "0")
        .env_remove("GTOPEN_HOST")
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let [said, wrong] = [out.stdout, out.stderr].map(|x| String::from_utf8(x).unwrap());
    assert!(!out.status.success());
    assert!(!said.contains("running at"), "{said}");
    assert!(wrong.contains("GTOpen may be running already"), "{wrong}");
    assert!(
        wrong.contains(&format!("http://127.0.0.1:{port}")),
        "{wrong}"
    );
}
