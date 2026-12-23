//! Format 3 bridge with native own-history links; unchanged conditional all-in values.
#[path = "research_sampled/allin_counts_v1.rs"]
pub mod allin_counts_v1;
#[path = "research_sampled/batch_queries_v1.rs"]
pub mod batch_queries_v1;
#[path = "research_sampled/observation_v1.rs"]
pub mod observation_v1;
#[path = "research_sampled/poker_reference_v1.rs"]
pub mod poker_reference_v1;
#[path = "research_sampled/policy_bank_v1.rs"]
pub mod policy_bank_v1;
#[path = "research_sampled/policy_walk_allin_v1.rs"]
pub mod policy_walk_allin_v1;
#[path = "research_sampled/policy_walk_v1.rs"]
pub mod policy_walk_v1;
#[path = "research_sampled/research_bounded_output_v1.rs"]
pub mod research_bounded_output_v1;
#[path = "research_sampled/state.rs"]
pub mod state;
use std::collections::BTreeMap;

use batch_queries_v1::Queries;
use observation_v1::Observation;
use poker_reference_v1::{Game, Key, sample_seed};
use policy_walk_allin_v1::PolicyWalk;
use serde_json::{Value, json};

fn read(p: &str) -> Value {
    serde_json::from_slice(&std::fs::read(p).unwrap()).unwrap()
}
fn run_bounded() -> Result<(), Box<dyn std::error::Error>> {
    let (a, output_limit) = research_bounded_output_v1::arguments(64_000_000)?;
    assert_eq!(a.len(), 5);
    assert!(!std::path::Path::new(&a[4]).exists());
    assert!(matches!(a[0].as_str(), "queries" | "walk" | "verify"));
    let context_source = std::fs::read_to_string(&a[1])?;
    let batch_source = std::fs::read_to_string(&a[2])?;
    let context: Value = serde_json::from_str(&context_source)?;
    let batch: Value = serde_json::from_str(&batch_source)?;
    let g = Game::new(&context);
    assert_eq!(batch["format"], 3);
    assert!(!batch["batch_id"].as_str().unwrap().is_empty());
    let limit = batch["query_limit"].as_u64().unwrap() as usize;
    assert!(limit <= 1_000_000);
    let seed = batch["seed"].as_u64().unwrap();
    let deals: Vec<[u8; 9]> = batch["deals"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            r.as_array()
                .unwrap()
                .iter()
                .map(|c| {
                    let x = c.as_u64().unwrap();
                    assert!(x < 52);
                    x as u8
                })
                .collect::<Vec<_>>()
                .try_into()
                .unwrap()
        })
        .collect();
    let equities = allin_counts_v1::equities(&batch, &deals);
    let q = Queries::build(&g, &deals, limit)?;
    let result = if a[0] == "queries" {
        let ids: BTreeMap<_, _> = q
            .observations
            .iter()
            .enumerate()
            .map(|(i, o)| (o.key(), i))
            .collect();
        assert_eq!(ids.len(), q.observations.len());
        let id = |k: Key| {
            *ids.get(&Observation::decode(k).key())
                .expect("ancestor observation missing")
        };
        let rows:Vec<_>=q.observations.iter().zip(&q.arities).map(|(o,&n)|{
   let k=o.key();let x=o.features();
   let history:Vec<_>=policy_bank_v1::own_history(&g,k).into_iter().map(|(prior,a,arity)|{
    let i=id(prior);assert_eq!(q.observations[i].actor,o.actor);assert_eq!(q.arities[i],arity);
    json!([i,a,arity])
   }).collect();
   json!({"hi":k.0.to_string(),"lo":k.1.to_string(),"actor":o.actor,"phase":o.phase,"n":n,
    "active_features":x.iter().enumerate().filter_map(|(i,v)|if *v==1.{Some(i)}else{None}).collect::<Vec<_>>(),
    "own_history":history})
  }).collect();
        json!({"format":3,"terminal_estimator":"conditional-preflop-allin-v1","context_source":context_source,"batch_source":batch_source,"raw_queries":q.raw_len(),"observations":rows})
    } else {
        let external = read(&a[3]);
        assert_eq!(external["format"], 3);
        assert_eq!(
            external["terminal_estimator"],
            "conditional-preflop-allin-v1"
        );
        assert!(
            external["context_source"].as_str() == Some(context_source.as_str()),
            "stale game context"
        );
        assert!(
            external["batch_source"].as_str() == Some(batch_source.as_str()),
            "stale sample batch"
        );
        let rows = external["policies"].as_array().unwrap();
        assert_eq!(rows.len(), q.observations.len());
        let mut policies = Vec::new();
        let mut reference = BTreeMap::<Key, (usize, [f64; 4])>::new();
        for (i, row) in rows.iter().enumerate() {
            let o = &q.observations[i];
            let k = o.key();
            let n = q.arities[i];
            assert_eq!(row["hi"], k.0.to_string());
            assert_eq!(row["lo"], k.1.to_string());
            assert_eq!(row["actor"].as_u64().unwrap() as usize, o.actor);
            assert_eq!(row["n"].as_u64().unwrap() as usize, n);
            let p: [f64; 4] = row["probabilities"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_f64().unwrap())
                .collect::<Vec<_>>()
                .try_into()
                .unwrap();
            assert!(p.iter().all(|v| v.is_finite() && *v >= 0.));
            assert!(p[n..].iter().all(|v| *v == 0.));
            assert!((p[..n].iter().sum::<f64>() - 1.).abs() < 1e-12);
            policies.push(p);
            assert!(reference.insert(k, (n, p)).is_none());
        }
        let cached = |k: Key, n: usize| {
            let i = q.lookup(k).expect("missing query");
            assert_eq!(n, q.arities[i]);
            policies[i]
        };
        let direct = |k: Key, n: usize| {
            let o = Observation::decode(k);
            assert_eq!(o.legal_actions(&g), n);
            let &(expected, p) = reference.get(&o.key()).unwrap();
            assert_eq!(n, expected);
            p
        };
        let mut records = Vec::new();
        let mut roots = Vec::new();
        let mut verified = 0;
        let mut error = 0f64;
        let mut cashflow_error = 0f64;
        for (i, d) in deals.iter().enumerate() {
            for updater in 0..2 {
                let rng = sample_seed(seed, i * 2 + updater);
                let mut walk = PolicyWalk::new(&g, &cached, d, updater, rng, equities[i]);
                let value = walk.pre(0);
                if a[0] == "verify" {
                    let mut independent =
                        PolicyWalk::new(&g, &direct, d, updater, rng, equities[i]);
                    let expected = independent.pre(0);
                    error = error.max((value - expected).abs());
                    assert_eq!(walk.rng, independent.rng);
                    assert_eq!(walk.records.len(), independent.records.len());
                    for (x, y) in walk.records.iter().zip(&independent.records) {
                        assert_eq!(x.key, y.key);
                        assert_eq!(x.tag, y.tag);
                        for a in 0..4 {
                            error = error.max((x.values[a] - y.values[a]).abs());
                        }
                    }
                    // Independent cash-flow formulation: replace only the preflop showdown
                    // leaves with deterministic utilities, then use the unchanged v1 walker.
                    let cash_game =
                        Game::new(&allin_counts_v1::cashflow_context(&context, equities[i]));
                    let mut cash =
                        policy_walk_v1::PolicyWalk::new(&cash_game, &cached, d, updater, rng);
                    cashflow_error = cashflow_error.max((value - cash.pre(0)).abs());
                    assert_eq!(walk.rng, cash.rng);
                    assert_eq!(walk.records.len(), cash.records.len());
                    for (x, y) in walk.records.iter().zip(&cash.records) {
                        assert_eq!(x.key, y.key);
                        assert_eq!(x.tag, y.tag);
                        for a in 0..4 {
                            cashflow_error = cashflow_error.max((x.values[a] - y.values[a]).abs());
                        }
                    }
                    verified += 1;
                }
                for r in walk.records {
                    let id = q.lookup(r.key).unwrap();
                    let o = &q.observations[id];
                    assert_eq!(o.actor, if r.tag > 0 { updater } else { 1 - updater });
                    records.push(json!([id, updater, r.tag, r.values]));
                }
                roots.push(json!([i, updater, value]));
            }
        }
        assert_eq!(error, 0.);
        assert!(cashflow_error < 1e-9);
        json!({"format":3,"batch_id":batch["batch_id"],"roots":roots,"records":records,"observations":q.observations.len(),
   "terminal_estimator":"conditional-preflop-allin-v1","verified_query_lookup_traversals":verified,"maximum_query_lookup_error":error,
   "verified_cashflow_traversals":verified,"maximum_cashflow_error":cashflow_error,"policies_frozen_across_updater_passes":true})
    };
    let bytes = serde_json::to_vec(&result)?;
    let mut status = serde_json::to_vec(
        &json!({"mode":a[0],"raw_queries":q.raw_len(),"observations":q.observations.len()}),
    )?;
    status.push(b'\n');
    research_bounded_output_v1::emit(
        Some((std::path::Path::new(&a[4]), &bytes)),
        &status,
        &[],
        output_limit,
    )?;
    Ok(())
}

fn main() {
    research_bounded_output_v1::entry(run_bounded);
}
