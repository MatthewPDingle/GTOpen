//! Game mixes of turn spots end to end through `solve-cli`: a generator solves a job of a published mix,
//! the job passes the check the pool's validator runs, made-up inputs, ranges and values are refused, and a
//! card that is too small for the mix keeps to the one before it. See `solver::datagen_turn`.

use std::{
    path::Path,
    process::{Command, Output},
};

use solver::{datagen, datagen_mix, datagen_turn};

fn cli(dir: &Path, args: &[&str]) -> Output {
    cli_at("dcfr", dir, args)
}

/// The same at the pace of an older version (`Algorithm::published`).
fn cli_at(pace: &str, dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_solve-cli"))
        .env("SOLVER_ALGO", pace)
        .current_dir(dir)
        .env("SOLVER_GPU", "0")
        .env("GTOPEN_MIX_URL", dir.join("published").join("mixes.json"))
        .env("GTOPEN_SITUATIONS_URL", dir.join("published"))
        .env("GTOPEN_MIX_EVERY_S", "0")
        .env_remove("GTOPEN_MIX_DIR")
        .args(args)
        .output()
        .expect("solve-cli runs")
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn answer(out: &Output) -> serde_json::Value {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout
        .lines()
        .rev()
        .find(|l| l.starts_with('{'))
        .unwrap_or_else(|| panic!("no JSON in: {}", text(out)));
    serde_json::from_str(line).unwrap()
}

fn rows(path: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn write_rows(path: &Path, rows: &[serde_json::Value]) {
    std::fs::write(
        path,
        rows.iter().map(|r| format!("{r}\n")).collect::<String>(),
    )
    .unwrap();
}

/// A random part with short stacks behind big pots, so the trees are small.
fn part() -> serde_json::Value {
    serde_json::json!({"kind": "random", "share": 1,
        "pot_types": [{"name": "4bet", "share": 1, "pot_bb": [60, 80]}],
        "tables": [{"share": 1, "pot_scale": [1, 1], "stack_bb": [34, 40]}],
        "rake": [{"share": 0.5, "pct": [0, 0], "cap_bb": [0, 0]}, {"share": 0.5, "pct": [0.05, 0.05], "cap_bb": [2, 4]}]})
}

#[test]
fn a_mix_of_turn_spots_is_solved_and_checked() {
    let dir = std::env::temp_dir().join(format!("gtopen_turn_{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(dir.join("published")).unwrap();
    let publish = |mixes: &[serde_json::Value]| {
        let file = serde_json::json!({"format": datagen_mix::MIXES_FORMAT, "mixes": mixes});
        std::fs::write(dir.join("published").join("mixes.json"), file.to_string()).unwrap();
    };
    let random = serde_json::json!({"id": 1, "needs_generator": datagen_turn::TURN_GENERATOR, "note": "Random turn spots",
        "parts": [part()], "turn": {"reached": 0, "spots": 2, "rounds": [2, 4]}});
    let mixed = serde_json::json!({"id": 2, "needs_generator": datagen_turn::TURN_GENERATOR, "note": "Turn spots",
        "parts": [part()], "turn": {"reached": 0.5, "spots": 2, "rounds": [2, 4]}, "min_card_gb": 1});
    let mut mixes = vec![random, mixed];
    publish(&mixes);

    let run = |who: &str, per_job: &str, cap: &str| {
        cli(
            &dir,
            &[
                "datagen",
                "run",
                "--contributor",
                who,
                "--jobs",
                "1",
                "--per-job",
                per_job,
                "--max-vram",
                cap,
            ],
        )
    };
    let out = run("alice", "7", "2");
    assert!(out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("game mix 2: Turn spots (turn spots, 50% of them from solved flops"),
        "{}",
        text(&out)
    );
    let job = datagen::mix_job("alice", 2, 0);
    let folder = dir.join("datagen_out").join("alice");
    let file = folder.join(format!("jobt-{job}.jsonl"));
    let solved = rows(&file);
    // whole deals of two: seven asked for makes eight
    assert_eq!(solved.len(), 10, "header, eight examples, done");
    assert_eq!(solved[0]["format"], datagen_turn::FORMAT_TURN);
    assert_eq!(solved[0]["menu"], datagen_turn::MENU_TURN);
    assert_eq!(solved[0]["mix"].as_u64(), Some(2));
    let of = |source: &str| {
        solved[1..9]
            .iter()
            .position(|r| r["source"] == source)
            .map(|i| i + 1)
            .unwrap_or_else(|| panic!("no {source} example in this job"))
    };
    let (random, reached) = (of("random"), of("reached"));
    for (i, r) in solved[1..9].iter().enumerate() {
        assert_eq!(
            (r["type"].as_str(), r["index"].as_u64()),
            (Some("example"), Some(i as u64))
        );
        assert_eq!(r["board"].as_str().unwrap().len(), 8, "a flop and a turn");
        assert!(r["exploit_pct_pot"].as_f64().unwrap() <= 0.2);
        assert_eq!(r["flop"].is_null(), r["source"] == "random");
    }

    // The validator's check: inputs drawn again, flop solves repeated for the ranges, values solved again.
    let check = |f: &Path| {
        cli(
            &dir,
            &["datagen", "verify", f.to_str().unwrap(), "--sample", "8"],
        )
    };
    let out = check(&file);
    assert!(out.status.success(), "{}", text(&out));
    let said = answer(&out);
    assert_eq!(
        (
            said["ok"].as_bool(),
            said["street"].as_str(),
            said["examples"].as_u64()
        ),
        (Some(true), Some("turn"), Some(8))
    );
    assert_eq!(said["resolved"].as_array().unwrap().len(), 8);
    assert_eq!(said["older_pace"], serde_json::json!([]));

    // Made-up inputs, ranges or values are refused.
    let bad = dir.join("bad.jsonl");
    let refused = |change: &dyn Fn(&mut Vec<serde_json::Value>), what: &str| {
        let mut changed = solved.clone();
        change(&mut changed);
        write_rows(&bad, &changed);
        let out = check(&bad);
        assert_eq!(out.status.code(), Some(2), "{what}: {}", text(&out));
    };
    refused(
        &|r| {
            r[random]["pot_bb"] = serde_json::json!(r[random]["pot_bb"].as_f64().unwrap() + 1.0);
        },
        "another pot",
    );
    refused(
        &|r| r[random]["range"] = r[reached]["range"].clone(),
        "other ranges on a random spot",
    );
    refused(
        &|r| {
            let both = r[reached]["range"].as_array().unwrap().clone();
            r[reached]["range"] = serde_json::json!([both[1], both[0]]);
        },
        "ranges the flop solve does not reach",
    );
    refused(
        &|r| {
            let other = r[if random == 1 { 2 } else { 1 }]["value"].clone();
            r[random]["value"] = other;
        },
        "another spot's values",
    );
    refused(
        &|r| {
            r.remove(3);
        },
        "a missing example",
    );

    // A machine whose card is too small for the flop solves keeps to the random turn spots of the mix before.
    let out = run("bob", "2", "0.5");
    assert!(out.status.success(), "{}", text(&out));
    let file = dir
        .join("datagen_out")
        .join("bob")
        .join(format!("jobt-{}.jsonl", datagen::mix_job("bob", 1, 0)));
    assert!(rows(&file)[1..3].iter().all(|r| r["source"] == "random"));
    assert!(check(&file).status.success());

    // A version that solves at the older pace stops at other answers. The check tries that pace too, so its
    // job matches as closely as one of this version. Deeper stacks, so that the two paces part.
    let mut deeper = part();
    deeper["pot_types"][0]["pot_bb"] = serde_json::json!([20, 24]);
    mixes.push(serde_json::json!({"id": 3, "needs_generator": datagen_turn::TURN_GENERATOR, "note": "Deeper turn spots",
        "parts": [deeper], "turn": {"reached": 0, "spots": 2, "rounds": [2, 4]}}));
    publish(&mixes);
    let args = ["datagen", "run", "--contributor", "carol", "--jobs", "1"];
    let args = [&args[..], &["--per-job", "8", "--max-vram", "2"]].concat();
    let file = dir
        .join("datagen_out")
        .join("carol")
        .join(format!("jobt-{}.jsonl", datagen::mix_job("carol", 3, 0)));
    let job_at = |pace: &str| -> Vec<datagen_turn::TurnRecord> {
        std::fs::remove_file(&file).ok();
        let out = cli_at(pace, &dir, args.as_slice());
        assert!(out.status.success(), "{}", text(&out));
        rows(&file)[1..9]
            .iter()
            .map(|r| serde_json::from_value(r.clone()).unwrap())
            .collect()
    };
    let (new, old) = (job_at("dcfr"), job_at("dcfr-published"));
    let apart = |a: &datagen_turn::TurnRecord, b: &datagen_turn::TurnRecord| {
        datagen_turn::compare_turn_values(&a.inputs.range, &a.values, &b.values).mean
    };
    let most = new
        .iter()
        .zip(&old)
        .map(|(a, b)| apart(a, b))
        .fold(0.0, f64::max);
    assert!(most > 0.001, "the two paces give the same answers: {most}");
    let out = check(&file);
    assert!(out.status.success(), "{}", text(&out));
    let said = answer(&out);
    for r in said["resolved"].as_array().unwrap() {
        assert!(r["mean_abs_diff"].as_f64().unwrap() <= 0.001, "{r}");
    }
    assert!(!said["older_pace"].as_array().unwrap().is_empty(), "{said}");
    std::fs::remove_dir_all(&dir).ok();
}
