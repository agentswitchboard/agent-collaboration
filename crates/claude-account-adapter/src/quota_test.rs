use super::*;
use switchboard_account_contracts::QuotaWindowKind;

#[test]
fn parses_short_weekly_and_bucket_windows() {
    let report = br#"{"five_hour":{"utilization":6.2,"resets_at":"2030-01-01T05:00:00Z"},"seven_day":{"utilization":35.0,"resets_at":null},"seven_day_opus":{"utilization":100.0,"resets_at":"2030-01-07T00:00:00+00:00"},"seven_day_oauth_apps":null}"#;
    let health = parse_claude_usage_json(report, 42).unwrap();
    assert_eq!(health.observed_at_ms, 42);
    assert_eq!(health.windows.len(), 2);
    let short = health
        .windows
        .iter()
        .find(|w| w.kind == QuotaWindowKind::Short)
        .unwrap();
    assert_eq!(short.used_percent(), 7);
    assert_eq!(short.window_minutes, 300);
    assert!(short.resets_at_ms.is_some());
    let weekly = health
        .windows
        .iter()
        .find(|w| w.kind == QuotaWindowKind::Weekly)
        .unwrap();
    assert_eq!(weekly.used_percent(), 35);
    assert_eq!(weekly.resets_at_ms, None);
    assert!(health.buckets["seven_day_opus"].exhausted());
    assert!(!health.buckets.contains_key("seven_day_oauth_apps"));
    assert_eq!(health.ordinary_usage_allowed, Some(true));
    assert_eq!(health.rate_limit_reached_type, None);
}

#[test]
fn an_exhausted_weekly_window_blocks_ordinary_usage() {
    let health = parse_claude_usage_json(
        br#"{"five_hour":{"utilization":10},"seven_day":{"utilization":100}}"#,
        1,
    )
    .unwrap();
    assert_eq!(health.ordinary_usage_allowed, Some(false));
    assert_eq!(
        health.rate_limit_reached_type,
        Some(RateLimitReachedType::WeeklyWindow)
    );
}

#[test]
fn refuses_malformed_usage() {
    for bad in [
        &b"[]"[..],
        br#"{}"#,
        br#"{"five_hour":null}"#,
        br#"{"five_hour":{"utilization":101}}"#,
        br#"{"five_hour":{"utilization":-1}}"#,
        br#"{"five_hour":{"utilization":"5"}}"#,
        br#"{"five_hour":{"utilization":5,"resets_at":"tomorrow"}}"#,
        br#"{"five_hour":{"utilization":5,"extra":1}}"#,
    ] {
        assert!(
            matches!(
                parse_claude_usage_json(bad, 1),
                Err(Error::MalformedUsage { .. })
            ),
            "{}",
            String::from_utf8_lossy(bad)
        );
    }
}

#[test]
fn a_rate_limit_refusal_reports_exhaustion_until_reset() {
    let health = rate_limit_health(
        ClaudeRateLimitRejection {
            kind: RateLimitReachedType::ShortWindow,
            window_minutes: Some(300),
            resets_at_ms: Some(9_000),
        },
        10,
    )
    .unwrap();
    assert_eq!(health.ordinary_usage_allowed, Some(false));
    assert_eq!(health.spend_control_reached, Some(false));
    assert!(health.windows[0].exhausted());
    assert_eq!(health.windows[0].resets_at_ms, Some(9_000));
    let spend = rate_limit_health(
        ClaudeRateLimitRejection {
            kind: RateLimitReachedType::SpendLimit,
            window_minutes: None,
            resets_at_ms: None,
        },
        10,
    )
    .unwrap();
    assert_eq!(spend.spend_control_reached, Some(true));
    assert!(spend.windows.is_empty());
}
