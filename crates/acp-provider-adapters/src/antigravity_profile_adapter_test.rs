use super::{NativeAntigravityCli, ProbeUnavailable, parse_status, parse_usage};

#[test]
fn signed_in_status_accepts_the_native_period_without_changing_the_principal() {
    let principal = parse_status("Signed in as alice@example.com (Google OAuth).\n").unwrap();
    assert_eq!(principal.as_deref(), Some("alice@example.com"));
    assert!(parse_status("not signed in").unwrap().is_none());
    for invalid in [
        "Signed in as  (Google OAuth).",
        "Signed in as two words (Google OAuth).",
        "Signed in as fixture (Google OAuth)..",
    ] {
        assert!(matches!(parse_status(invalid), Err(ProbeUnavailable)));
    }
}

fn usage_envelope(gemini_buckets: serde_json::Value) -> serde_json::Value {
    serde_json::json!({
        "conversation_id": "",
        "status": "SUCCESS",
        "response": "...",
        "command": {
            "name": "usage",
            "data": {
                "groups": [
                    {"name": "Gemini Models", "buckets": gemini_buckets},
                    {"name": "Claude and GPT models", "buckets": [
                        {"id": "3p-weekly", "window": "weekly", "remaining_fraction": 1},
                        {"id": "3p-5h", "window": "5h", "remaining_fraction": 1}
                    ]}
                ]
            }
        }
    })
}

#[test]
fn native_usage_preserves_exhausted_and_disabled_windows() {
    let report = usage_envelope(serde_json::json!([
        {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0,
         "reset_time": "2026-12-12T21:52:32Z"},
        {"id": "gemini-5h", "window": "5h", "disabled": true, "remaining_fraction": 1}
    ]));
    let usage = parse_usage(&serde_json::to_vec(&report).unwrap()).unwrap();
    let gemini = usage.gemini.unwrap();
    assert_eq!(gemini.len(), 2);
    assert_eq!(gemini[0].remaining_fraction, 0.0);
    assert_eq!(
        gemini[0].reset_time,
        Some("2026-12-12T21:52:32Z".parse().unwrap())
    );
    assert!(!gemini[0].disabled);
    assert_eq!(gemini[1].id, "gemini-5h");
    assert!(gemini[1].disabled);
    let third_party = usage.third_party.unwrap();
    assert_eq!(third_party.len(), 2);
    assert!(
        third_party
            .iter()
            .all(|bucket| bucket.remaining_fraction == 1.0)
    );
}

#[test]
fn native_usage_preserves_fractional_headroom_and_reset_times() {
    let report = usage_envelope(serde_json::json!([
        {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.8624428510665894,
         "reset_time": "2026-12-18T13:07:04Z"},
        {"id": "gemini-5h", "window": "5h", "remaining_fraction": 0.9636653661727905,
         "reset_time": "2026-12-12T09:07:04Z"}
    ]));
    let usage = parse_usage(&serde_json::to_vec(&report).unwrap()).unwrap();
    let gemini = usage.gemini.unwrap();
    assert_eq!(gemini.len(), 2);
    assert_eq!(gemini[0].remaining_fraction, 0.8624428510665894);
    assert_eq!(
        gemini[0].reset_time,
        Some("2026-12-18T13:07:04Z".parse().unwrap())
    );
    assert_eq!(gemini[1].remaining_fraction, 0.9636653661727905);
    assert_eq!(
        gemini[1].reset_time,
        Some("2026-12-12T09:07:04Z".parse().unwrap())
    );
    assert!(gemini.iter().all(|bucket| !bucket.disabled));
}

#[test]
fn only_successful_usage_commands_supply_quota() {
    let mut report = usage_envelope(serde_json::json!([]));
    report["status"] = "ERROR".into();
    assert!(matches!(
        parse_usage(&serde_json::to_vec(&report).unwrap()),
        Err(ProbeUnavailable)
    ));
    report["status"] = "SUCCESS".into();
    report["command"]["name"] = "other".into();
    assert!(matches!(
        parse_usage(&serde_json::to_vec(&report).unwrap()),
        Err(ProbeUnavailable)
    ));
}

#[test]
fn status_and_usage_are_bounded_to_the_native_format() {
    assert_eq!(
        parse_status("Signed in as fixture (Google OAuth)\n")
            .unwrap()
            .as_deref(),
        Some("fixture")
    );
    assert!(parse_status("Error: not signed in").unwrap().is_none());
    assert!(parse_status("Signed in as ").is_err());
    let usage=parse_usage(br#"{"groups":[{"buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":0,"reset_time":"2026-12-12T21:52:32Z"},{"id":"gemini-5h","window":"5h","remaining_fraction":1,"disabled":true}]}]}"#).unwrap();
    let gemini = usage.gemini.unwrap();
    assert_eq!(gemini[0].remaining_fraction, 0.0);
    assert!(gemini[1].disabled);
    assert!(usage.third_party.is_none());
    assert!(
        parse_usage(
            br#"[{"buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":2}]}]"#
        )
        .is_err()
    );
    let launch = NativeAntigravityCli {
        executable: "agy".into(),
    }
    .launch(std::path::Path::new("/fixture"))
    .unwrap();
    assert!(matches!(
        launch.env_policy,
        acp_client_runtime::LaunchEnvPolicy::ClearAndAllowlist
    ));
    assert!(
        launch
            .environment
            .contains(&("HOME".into(), "/fixture".into()))
    );
}
