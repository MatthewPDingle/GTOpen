//! The reports a size run writes, one per size: they belong to the run.

mod mw_server;

use std::time::Duration;

use mw_server::Server;
use serde_json::{json, Value};

fn request(name: &str, pot: u32, sizes: &[u32]) -> Value {
    let row = |bet: &str| json!({"bet": bet, "raise": "", "donk": ""});
    let side = json!([row("50"), row(""), row("")]);
    let mut req = json!({
        "name": name, "boards": ["AhKs2d", "Qh7s2d", "9h8s3d"], "max_iterations": 20, "target": 1e-6,
        "spot": {
            "board": "AhKs2d", "range_oop": "AA,QQ,T9s", "range_ip": "KK,JJ,A5s",
            "starting_pot": pot, "effective_stack": 40, "oop": side, "ip": side,
        },
    });
    if !sizes.is_empty() {
        req["sweep"] = json!({
            "player": 0, "sizes": sizes, "refine": 0, "target": 1e-6, "max_iterations": 20,
        });
    }
    req
}

fn wait(s: &Server, until: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..6000 {
        let st = s.get("/api/reports/status");
        if until(&st) {
            return st;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the report did not get there");
}

fn ended(st: &Value) -> bool {
    st["running"] == false && st["queue"] == json!([])
}

#[test]
fn a_size_report_stays_while_its_run_writes_it() {
    let s = Server::start("size-reports-run");
    s.post("/api/reports/run", request("BTN vs BB", 20, &[33, 75]));
    wait(&s, |st| st["done"] == 1);
    // (the name as the disk has it: a dot or a slash is not in the file's)
    for name in ["BTN vs BB size 33", "BTN vs BB", "BTN/ vs BB size 75"] {
        let (code, why) = s.refused("/api/reports/delete", json!({"name": name}));
        assert_eq!(code, 409, "{name}: {why}");
        assert!(why.contains("still running"), "{why}");
    }
    let st = wait(&s, ended);
    assert_eq!((&st["done"], &st["error"]), (&json!(3), &json!("")));
    // when the run is over any of them can go
    s.post("/api/reports/delete", json!({"name": "BTN vs BB size 33"}));
    s.refused("/api/reports/get", json!({"name": "BTN vs BB size 33"}));
}

/// The library: a report's name, and the size run it says it belongs to.
fn library(s: &Server) -> Vec<(String, Option<String>)> {
    let text = |v: &Value| v.as_str().map(str::to_string);
    let list = s.get("/api/reports");
    let of = |r: &Value| (text(&r["name"]).unwrap(), text(&r["sweep_parent"]));
    let mut names: Vec<_> = list.as_array().unwrap().iter().map(of).collect();
    names.sort();
    names
}

#[test]
fn a_report_written_over_a_size_run_takes_the_place_of_its_size_reports_too() {
    let s = Server::start("size-reports-again");
    let run = |mut req: Value| {
        req["boards"] = json!(["AhKs2d"]);
        s.post("/api/reports/queue", req);
        assert_eq!(wait(&s, ended)["error"], "");
    };
    let of = |name: &str, run: &str| (name.to_string(), Some(run.to_string()));
    let own = |name: &str| (name.to_string(), None);
    run(request("spot", 20, &[25, 50, 125]));
    // a report of the user's own under the name of a size report is no size report
    run(request("spot size 25", 20, &[]));
    // the same name again, for another pot and other sizes
    run(request("spot", 90, &[33, 50]));
    let sizes = [of("spot size 33", "spot"), of("spot size 50", "spot")];
    let rest = [own("spot"), own("spot size 25")];
    assert_eq!(library(&s), [&rest[..], &sizes[..]].concat());
    let pot = |name: &str| {
        s.post("/api/reports/get", json!({"name": name}))["spot"]["starting_pot"].clone()
    };
    assert_eq!(pot("spot size 50"), 90.0);
    // and as an ordinary report
    run(request("spot", 20, &[]));
    assert_eq!(library(&s), rest);
    assert_eq!(pot("spot"), 20.0);
}

#[test]
fn names_that_differ_in_case_only_do_not_wait_for_one_another() {
    let s = Server::start("size-reports-case");
    s.post("/api/reports/queue", request("running", 20, &[33, 75]));
    s.post("/api/reports/queue", request("BTN vs BB", 20, &[]));
    for name in ["btn vs bb", "Running"] {
        let (code, why) = s.refused("/api/reports/queue", request(name, 90, &[]));
        assert_eq!(code, 409, "{why}");
        assert!(why.contains("already running or waiting"), "{why}");
    }
}

#[test]
fn stop_is_for_the_report_it_names_not_the_next_one() {
    let s = Server::start("size-reports-stop");
    s.post("/api/reports/queue", request("first", 20, &[]));
    s.post("/api/reports/queue", request("second", 20, &[33, 75]));
    wait(&s, |st| st["name"] == "second");
    // pressed for "first", which has ended since
    s.post("/api/reports/stop", json!({"name": "first"}));
    let st = wait(&s, ended);
    assert_eq!((&st["name"], &st["done"]), (&json!("second"), &json!(3)));
    let done = |name: &str| s.post("/api/reports/get", json!({"name": name}))["complete"].clone();
    assert_eq!((done("first"), done("second")), (json!(true), json!(true)));
    // its own name stops it, and so does no name (a page from before)
    for named in [json!({"name": "THIRD"}), Value::Null] {
        s.post("/api/reports/queue", request("third", 90, &[25, 50, 125]));
        s.post("/api/reports/stop", named);
        assert!(wait(&s, ended)["done"].as_u64().unwrap() < 3);
        assert_eq!(done("third"), false);
    }
}
