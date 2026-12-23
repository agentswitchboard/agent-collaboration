use super::*;
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use serde_json::json;

#[test]
fn rate_limits_keep_exact_retry_deadlines_without_plan_windows() {
    let mut reach = ReachTracker::new(&["deadline", "overflow"]);
    hegel::Hegel::new(|case| {
        let now = case.draw(gs::integers::<i64>().min_value(0));
        let retry = case.draw(gs::integers::<u64>());
        let bytes = json!({"status":429,"retry_after_secs":retry}).to_string();
        let parsed = parse_grok_rate_limit_error(bytes.as_bytes(), now);
        let expected = i128::from(now) + i128::from(retry) * 1000;
        if let Ok(ms) = i64::try_from(expected) {
            let health = parsed.unwrap();
            assert_eq!(health.reset_at_ms, Some(ms));
            assert_eq!(
                health.rate_limit_reached_type,
                Some(RateLimitReachedType::AccountQuota)
            );
            assert!(health.windows.is_empty());
            reach.mark("deadline");
        } else {
            assert_eq!(parsed, Err(Error::InvalidQuota));
            reach.mark("overflow");
        }
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    reach.assert_all_reached();
    assert!(parse_grok_rate_limit_error(br#"{"status":200}"#, 1).is_err());
    let spend = parse_grok_rate_limit_error(
        br#"{"error":{"code":"spend_limit_exceeded","reset":"1970-01-01T00:00:05Z"}}"#,
        2,
    )
    .unwrap();
    assert_eq!(spend.reset_at_ms, Some(5000));
    assert_eq!(spend.spend_control_reached, Some(true));
}

#[test]
fn usage_requires_a_bounded_numeric_observation() {
    let mut reach = ReachTracker::new(&["valid", "invalid", "malformed"]);
    hegel::Hegel::new(|case| {
        let used = case.draw(gs::integers::<i16>());
        if case.draw(gs::booleans()) {
            assert!(parse_grok_usage_json(&used.to_le_bytes(), 1).is_err());
            let truncated = format!(r#"{{"weekly":{{"used_percent":{used}"#);
            assert!(parse_grok_usage_json(truncated.as_bytes(), 1).is_err());
            reach.mark("malformed");
            return;
        }
        let reset = case.draw(gs::integers::<i64>().min_value(0));
        let wire = json!({"weekly":{"used_percent":used,"resets_at_ms":reset}}).to_string();
        let result = parse_grok_usage_json(wire.as_bytes(), 1);
        if (0..=100).contains(&used) {
            let health = result.unwrap();
            let window = health.windows.first().unwrap();
            assert_eq!(i16::from(window.used_percent()), used);
            assert_eq!(
                window.remaining_basis_points(),
                u32::try_from(100 - used).unwrap() * 100
            );
            assert_eq!(window.resets_at_ms, Some(reset));
            reach.mark("valid");
        } else {
            assert!(result.is_err());
            reach.mark("invalid");
        }
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    reach.assert_all_reached();
    for input in [
        "",
        "{}",
        "null",
        r#"{"weekly":{}}"#,
        r#"{"used":1,"remaining":0,"limit":100}"#,
        r#"{"status":"unauthenticated","used":0,"limit":1}"#,
        r#"{"error":"leader unavailable"}"#,
    ] {
        assert!(
            parse_grok_usage_json(input.as_bytes(), 1).is_err(),
            "{input}"
        );
    }
    let health = parse_grok_usage_json(
        br#"{"remaining":30,"limit":40,"reset":"1970-01-01T00:01:00Z"}"#,
        1,
    )
    .unwrap();
    let w = health.windows.first().unwrap();
    assert_eq!((w.used_percent(), w.resets_at_ms), (25, Some(60_000)));
}
