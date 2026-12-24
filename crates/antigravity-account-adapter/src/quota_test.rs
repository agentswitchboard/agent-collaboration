use super::*;
use serde_json::json;

fn envelope(gemini: serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "conversation_id": "",
        "status": "SUCCESS",
        "response": "...",
        "command": {
            "name": "usage",
            "data": {
                "groups": [
                    {"name": "Gemini Models", "buckets": gemini},
                    {"name": "Claude and GPT models", "buckets": [
                        {"id": "3p-weekly", "window": "weekly", "remaining_fraction": 1},
                        {"id": "3p-5h", "window": "5h", "remaining_fraction": 0.25,
                         "reset_time": "2030-01-01T05:00:00Z"}
                    ]}
                ]
            }
        }
    }))
    .unwrap()
}

#[test]
fn the_envelope_named_and_bare_shapes_parse_identically() {
    let buckets = json!([
        {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.8624428510665894,
         "reset_time": "2030-01-07T00:00:00Z"},
        {"id": "gemini-5h", "window": "5h", "remaining_fraction": 0.9636653661727905,
         "reset_time": "2030-01-01T05:00:00+05:00"}
    ]);
    let named = serde_json::to_vec(&json!({"groups": [{"buckets": buckets}]})).unwrap();
    let bare = serde_json::to_vec(&json!([{"buckets": buckets}])).unwrap();
    let wrapped = serde_json::to_vec(&json!({
        "status": "SUCCESS",
        "command": {"name": "usage", "data": {"groups": [{"buckets": buckets}]}}
    }))
    .unwrap();
    let health = parse_agy_usage_json(&named, 7).unwrap();
    assert_eq!(parse_agy_usage_json(&bare, 7).unwrap(), health);
    assert_eq!(parse_agy_usage_json(&wrapped, 7).unwrap(), health);
    assert_eq!(health.observed_at_ms, 7);
    assert_eq!(health.windows.len(), 2);
    let weekly = health
        .windows
        .iter()
        .find(|w| w.kind == QuotaWindowKind::Weekly)
        .unwrap();
    assert_eq!(weekly.window_minutes, 10_080);
    assert_eq!(weekly.used_percent(), 14);
    assert_eq!(weekly.remaining_basis_points(), 8_625);
    assert_eq!(weekly.resets_at_ms, Some(1_893_974_400_000));
    let short = health
        .windows
        .iter()
        .find(|w| w.kind == QuotaWindowKind::Short)
        .unwrap();
    assert_eq!(short.window_minutes, 300);
    assert_eq!(short.used_percent(), 4);
    assert_eq!(short.resets_at_ms, Some(1_893_456_000_000));
    assert_eq!(health.ordinary_usage_allowed, Some(true));
    assert_eq!(health.spend_control_reached, Some(false));
    assert_eq!(health.rate_limit_reached_type, None);
}

#[test]
fn empty_and_disabled_gemini_windows_block_ordinary_usage() {
    let report = envelope(json!([
        {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0,
         "reset_time": "2026-12-12T21:52:32Z"},
        {"id": "gemini-5h", "window": "5h", "disabled": true, "remaining_fraction": 1}
    ]));
    let health = parse_agy_usage_json(&report, 1).unwrap();
    assert_eq!(health.ordinary_usage_allowed, Some(false));
    assert_eq!(health.spend_control_reached, Some(false));
    assert_eq!(
        health.rate_limit_reached_type,
        Some(RateLimitReachedType::WeeklyWindow)
    );
    assert!(health.windows.iter().all(QuotaWindow::exhausted));
    assert!(
        health.buckets["gemini-5h"].exhausted(),
        "disabled is never headroom"
    );
    assert_eq!(health.buckets["gemini-5h"].remaining_percent(), Some(0));
    assert_eq!(
        health.buckets["gemini-weekly"].resets_at_ms,
        Some(1_797_112_352_000)
    );
    assert!(!health.buckets["3p-weekly"].exhausted());
    assert_eq!(health.buckets["3p-5h"].used_percent(), Some(75));
    // A disabled bucket alone, at full remaining fraction, still blocks.
    let disabled_only = envelope(json!([
        {"id": "gemini-5h", "window": "5h", "disabled": true, "remaining_fraction": 1}
    ]));
    let health = parse_agy_usage_json(&disabled_only, 1).unwrap();
    assert_eq!(health.ordinary_usage_allowed, Some(false));
    assert_eq!(
        health.rate_limit_reached_type,
        Some(RateLimitReachedType::ShortWindow)
    );
}

#[test]
fn a_sliver_of_headroom_is_not_exhaustion_and_recovery_reads_healthy() {
    let sliver = envelope(json!([
        {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.001}
    ]));
    let health = parse_agy_usage_json(&sliver, 1).unwrap();
    let weekly = health.windows[0];
    assert_eq!(weekly.used_percent(), 99);
    assert_eq!(weekly.remaining_basis_points(), 10);
    assert!(!weekly.exhausted());
    assert_eq!(health.ordinary_usage_allowed, Some(true));
    let full = envelope(json!([
        {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 1}
    ]));
    let health = parse_agy_usage_json(&full, 2).unwrap();
    assert_eq!(health.windows[0].used_percent(), 0);
    assert_eq!(health.windows[0].remaining_basis_points(), 10_000);
    assert_eq!(
        (health.ordinary_usage_allowed, health.spend_control_reached),
        (Some(true), Some(false))
    );
}

#[test]
fn an_unknown_window_stays_a_bucket_and_an_empty_one_still_blocks() {
    let report = envelope(json!([
        {"id": "gemini-monthly", "window": "billing-cycle", "remaining_fraction": 0}
    ]));
    let health = parse_agy_usage_json(&report, 1).unwrap();
    assert!(health.windows.is_empty());
    assert!(health.buckets["gemini-monthly"].exhausted());
    assert_eq!(health.ordinary_usage_allowed, Some(false));
    assert_eq!(
        health.rate_limit_reached_type,
        Some(RateLimitReachedType::ModelBucket)
    );
    // An exhausted third-party bucket blocks only that model family.
    let third = serde_json::to_vec(&json!({"groups": [{"buckets": [
        {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.5},
        {"id": "3p-weekly", "window": "weekly", "remaining_fraction": 0}
    ]}]}))
    .unwrap();
    let health = parse_agy_usage_json(&third, 1).unwrap();
    assert_eq!(health.ordinary_usage_allowed, Some(true));
    assert!(health.buckets["3p-weekly"].exhausted());
    assert_eq!(health.rate_limit_reached_type, None);
}

#[test]
fn window_spellings_map_to_minutes() {
    for (window, minutes) in [
        ("5h", Some(300)),
        ("30m", Some(30)),
        ("1d", Some(1_440)),
        ("1w", Some(10_080)),
        ("daily", Some(1_440)),
        ("weekly", Some(10_080)),
        ("0h", None),
        ("h", None),
        ("5x", None),
        ("-5h", None),
        ("99999999999h", None),
    ] {
        assert_eq!(window_minutes(window), minutes, "{window}");
    }
}

#[test]
fn malformed_reports_and_out_of_range_fractions_are_refused() {
    let one = |bucket: serde_json::Value| {
        serde_json::to_vec(&json!({"groups": [{"buckets": [bucket]}]})).unwrap()
    };
    let mut cases = vec![
        b"not json".to_vec(),
        b"{}".to_vec(),
        b"[]".to_vec(),
        br#"{"groups":[]}"#.to_vec(),
        br#"{"groups":[{"buckets":[]}]}"#.to_vec(),
        br#"{"groups":[{"buckets":[{"id":"gemini-5h","window":"5h","remaining_fraction":1e400}]}]}"#
            .to_vec(),
        one(json!({"id": "gemini-5h", "window": "5h", "remaining_fraction": -0.1})),
        one(json!({"id": "gemini-5h", "window": "5h", "remaining_fraction": 1.0001})),
        one(json!({"id": "gemini-5h", "window": "5h", "remaining_fraction": "0.5"})),
        one(json!({"id": "gemini-5h", "window": "", "remaining_fraction": 0.5})),
        one(json!({"id": " ", "window": "5h", "remaining_fraction": 0.5})),
        one(json!({"id": "gemini-5h", "window": "5h", "remaining_fraction": 0.5,
                   "reset_time": "tomorrow"})),
        one(json!({"id": "gemini-5h", "window": "5h", "remaining_fraction": 0.5,
                   "reset_time": "2100-02-29T00:00:00Z"})),
        one(json!({"id": "other-5h", "window": "5h", "remaining_fraction": 2})),
        one(json!({"id": "other-5h", "window": "5h", "remaining_fraction": 0.5})),
        serde_json::to_vec(&json!({"groups": [{"buckets": [
            {"id": "gemini-5h", "window": "5h", "remaining_fraction": 0.5},
            {"id": "gemini-5h", "window": "5h", "remaining_fraction": 0.4}
        ]}]}))
        .unwrap(),
    ];
    let mut failed = serde_json::from_slice::<serde_json::Value>(&envelope(json!([]))).unwrap();
    failed["status"] = "ERROR".into();
    cases.push(serde_json::to_vec(&failed).unwrap());
    failed["status"] = "SUCCESS".into();
    failed["command"]["name"] = "other".into();
    cases.push(serde_json::to_vec(&failed).unwrap());
    for bad in cases {
        assert!(
            matches!(
                parse_agy_usage_json(&bad, 1),
                Err(Error::MalformedUsage { .. })
            ),
            "{}",
            String::from_utf8_lossy(&bad)
        );
    }
}
