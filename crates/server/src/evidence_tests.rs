use super::*;

fn request() -> serde_json::Value {
    let p = serde_json::json!({"call":vec![0.2;169],"raise":vec![0.3;169],"jam":vec![0.0;169]});
    serde_json::json!({"cfg":{"positions":["BTN","SB","BB"],"posts":[0,0.5,1],"stack":100,
        "open_raises":[2.5],"raise_mults":[3],"realization":"raw"},"seat":0,"bucket":0,
        "profile":{"name":"Old saved fixture","buckets":[p.clone(),p.clone(),p.clone(),p.clone(),p]}})
}

#[tokio::test]
async fn separate_four_bet_editor_range_and_legacy_fallback() {
    let mut value = request();
    value["bucket"] = serde_json::json!(4);
    value["vs_4bet"] = serde_json::json!(true);
    for key in ["reraise", "vs_4bet"] {
        if key == "vs_4bet" {
            value["profile"]["response"] =
                serde_json::json!({"vs_4bet":value["profile"]["buckets"][4]});
        }
        let Json(evidence) =
            pf_model_evidence(Json(serde_json::from_value(value.clone()).unwrap()))
                .await
                .unwrap();
        assert_eq!(evidence.policy_key.as_deref(), Some(key));
    }
    value["cold"] = serde_json::json!(true);
    let err = pf_model_evidence(Json(serde_json::from_value(value).unwrap()))
        .await
        .unwrap_err();
    assert_eq!(err.0, StatusCode::BAD_REQUEST);
}

#[test]
fn profile_files_accept_missing_or_null_four_bet_stats_and_check_new_fields() {
    let mut profile = request()["profile"].take();
    check_profile_file(&profile).unwrap();
    for v in [serde_json::Value::Null, 0.into(), 100.into()] {
        profile["stats"]["fold_to_4bet"] = v;
        check_profile_file(&profile).unwrap();
    }
    for v in [(-1).into(), 101.into(), "75".into()] {
        profile["stats"]["fold_to_4bet"] = v;
        assert!(check_profile_file(&profile)
            .unwrap_err()
            .contains("fold_to_4bet"));
    }
    profile["stats"]["fold_to_4bet"] = 75.into();
    profile["response"] = serde_json::json!({"vs_4bet":profile["buckets"][4]});
    profile["response"]["vs_4bet"]["jam"] = serde_json::json!([]);
    assert!(check_profile_file(&profile)
        .unwrap_err()
        .contains("vs_4bet"));
}

#[tokio::test]
async fn model_evidence_needs_no_live_session_and_returns_a_direct_object() {
    let req = serde_json::from_value(request()).unwrap();
    let Json(evidence) = pf_model_evidence(Json(req)).await.unwrap();
    assert_eq!(evidence.kind, "saved_policy");
    let json = serde_json::to_value(evidence).unwrap();
    assert!(json.get("summary").is_some());
    assert!(json.get("profile").is_none());
    assert!(json.get("sample_count").is_none());
}

#[tokio::test]
async fn model_evidence_rejects_bad_input_without_building_a_game() {
    let mut value = request();
    value["seat"] = serde_json::json!(3);
    let error = pf_model_evidence(Json(serde_json::from_value(value).unwrap()))
        .await
        .unwrap_err();
    assert_eq!(error.0, StatusCode::BAD_REQUEST);
    let mut value = request();
    value["unexpected"] = serde_json::json!(true);
    assert!(serde_json::from_value::<PfModelEvidenceRequest>(value).is_err());
}

#[tokio::test]
async fn sizing_capabilities_are_explicit_and_old_profiles_use_their_existing_rule() {
    let Json(caps) = pf_capabilities().await;
    assert_eq!(caps["raise_multiples"], true);
    assert_eq!(caps["model_evidence_sizing"], true);
    let req = serde_json::from_value(request()).unwrap();
    let Json(evidence) = pf_model_evidence(Json(req)).await.unwrap();
    assert_eq!(evidence.sizing.unwrap().kind, "fallback");
}
