use super::*;
use hegel::generators as gs;
use reach_test_support::ReachTracker;
use serde_json::json;
use vendor_protocol::codex::CodexRequest;

#[test]
fn sparse_and_full_reads_preserve_missing_fields_and_reject_invalid_percentages() {
    let mut reach =
        ReachTracker::new(&["invalid", "window", "omitted", "null", "blocked", "clear"]);
    hegel::Hegel::new(|case| {
        let used = case.draw(gs::integers::<i32>().min_value(-10).max_value(110));
        let seconds = case.draw(gs::integers::<i32>());
        let weekly = case.draw(gs::booleans());
        let minutes = if weekly { 10080 } else { 300 };
        let mut limits =
            json!({"primary":{"usedPercent":used,"windowDurationMins":minutes,"resetsAt":seconds}});
        let (label, expected) = match case.draw(gs::integers::<u8>().max_value(3)) {
            0 => ("omitted", None),
            1 => {
                limits["spendControlReached"] = Value::Null;
                ("null", None)
            }
            2 => {
                limits["spendControlReached"] = json!(true);
                ("blocked", Some(true))
            }
            _ => {
                limits["spendControlReached"] = json!(false);
                ("clear", Some(false))
            }
        };
        let body = json!({"rateLimits":limits});
        let full = NullableGetAccountRateLimitsParams::decode_response(body.to_string().as_bytes())
            .unwrap();
        let mapped = map_rate_limits_read(full, 42);
        let sparse = map_rate_limits_updated(serde_json::from_value(body).unwrap(), 42);
        if !(0..=100).contains(&used) {
            assert!(mapped.is_err() && sparse.is_err());
            reach.mark("invalid");
            return;
        }
        let health = mapped.unwrap();
        assert_eq!(health, sparse.unwrap());
        assert_eq!(health.observed_at_ms, 42);
        assert_eq!(health.spend_control_reached, expected);
        assert_eq!(health.ordinary_usage_allowed, None);
        assert_eq!(health.windows.len(), 1);
        let window = health.windows[0];
        assert_eq!(i32::from(window.used_percent()), used);
        assert_eq!(window.resets_at_ms, Some(i64::from(seconds) * 1000));
        assert_eq!(
            window.kind,
            if weekly {
                switchboard_account_contracts::QuotaWindowKind::Weekly
            } else {
                switchboard_account_contracts::QuotaWindowKind::Short
            }
        );
        reach.mark("window");
        reach.mark(label);
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    reach.assert_all_reached();
    eprintln!("{reach:?}");
}

#[test]
fn framing_rejects_ambiguous_invalid_and_oversized_input() {
    for frame in [
        "{",
        "[]",
        r#"{"id":true,"result":{}}"#,
        r#"{"id":1,"result":null,"error":{"code":1,"message":"no"}}"#,
        r#"{"id":1,"error":{}}"#,
        r#"{"method":2,"params":{}}"#,
        r#"{"method":"account/updated","params":{"authMode":"unknown"}}"#,
    ] {
        assert!(
            decode_json_rpc_response(frame.as_bytes()).is_err(),
            "{frame}"
        );
    }
    let mut large = br#"{"id":1,"result":null}"#.to_vec();
    large.resize(16 * 1024 * 1024 + 1, b' ');
    assert!(decode_json_rpc_response(&large).is_err());
    assert!(matches!(
        decode_json_rpc_response(br#"{"id":1,"error":{"code":-1,"message":"failure"}}"#).unwrap(),
        JsonRpcFrame::Error { code: -1, .. }
    ));
}

#[test]
fn external_token_injection_is_always_refused() {
    let params=serde_json::from_value(json!({"type":"chatgptAuthTokens","accessToken":"fixture","chatgptAccountId":"workspace","chatgptPlanType":null})).unwrap();
    assert!(matches!(
        validate_login_start_params(&params),
        Err(Error::ForbiddenAuthTokenInjection)
    ));
}

#[test]
fn principal_requires_routing_and_matches_account_and_email() {
    let slot = PrincipalSlotId::new_v7(1, [8; 10]);
    let mut body = json!({"requiresOpenaiAuth":true,"account":{"type":"chatgpt","email":null,"planType":"plus"}});
    let probe = |value: &Value, expected: Option<&LocalPrincipalDigest>| {
        map_account_read(
            GetAccountParams::decode_response(value.to_string().as_bytes()).unwrap(),
            expected,
            slot,
        )
    };
    assert!(probe(&body, None).is_err());
    body["workspaceRouting"] = json!({"chatgptAccountId":"one","backendOrigin":"https://example.invalid","accountRoutingOverride":"NO_CONSTRAINT"});
    let expected =
        LocalPrincipalDigest::try_from(format!("{:x}", sha2::Sha512::digest(b"chatgpt:one:")))
            .unwrap();
    assert!(
        matches!(probe(&body,Some(&expected)).unwrap(),AuthProbeResult::Authenticated{local_digest,..} if local_digest==expected)
    );
    body["account"]["email"] = json!("different");
    assert!(matches!(
        probe(&body, Some(&expected)).unwrap(),
        AuthProbeResult::PrincipalMismatch { .. }
    ));
    body["account"]["email"] = Value::Null;
    body["workspaceRouting"]["chatgptAccountId"] = json!("two");
    assert!(matches!(
        probe(&body, Some(&expected)).unwrap(),
        AuthProbeResult::PrincipalMismatch { .. }
    ));
    body["account"] = json!({"type":"apiKey"});
    assert!(matches!(
        probe(&body, None).unwrap(),
        AuthProbeResult::ReauthRequired { .. }
    ));
    body["account"] = Value::Null;
    assert_eq!(probe(&body, None).unwrap(), AuthProbeResult::SignedOut);
}

#[test]
fn missing_windows_remain_absent_and_overflow_cannot_fabricate_a_reset() {
    let map = |body: Value| {
        map_rate_limits_read(
            NullableGetAccountRateLimitsParams::decode_response(body.to_string().as_bytes())
                .unwrap(),
            12,
        )
    };
    let health=map(json!({"rateLimits":{"primary":null,"secondary":{"usedPercent":98,"windowDurationMins":10080}}})).unwrap();
    assert_eq!(health.windows.len(), 1);
    assert_eq!(health.windows[0].window_minutes, 10080);
    assert_eq!(health.windows[0].resets_at_ms, None);
    assert!(map(json!({"rateLimits":{"primary":{"usedPercent":1,"windowDurationMins":300,"resetsAt":i64::MAX}}})).is_err());
    assert!(
        map(json!({"rateLimits":{"primary":{"usedPercent":1,"windowDurationMins":0}}})).is_err()
    );
}

#[test]
fn account_null_and_omission_are_distinct_signals() {
    for (params, signal) in [
        (json!({}), AccountUpdateSignal::AuthChanged),
        (json!({"authMode":null}), AccountUpdateSignal::SignedOut),
        (
            json!({"authMode":"chatgpt"}),
            AccountUpdateSignal::AuthChanged,
        ),
    ] {
        let frame = json!({"method":"account/updated","params":params});
        assert!(
            matches!(decode_json_rpc_response(frame.to_string().as_bytes()).unwrap(),JsonRpcFrame::Notification(CodexWireNotification::Account(actual)) if actual==signal)
        );
    }
}
