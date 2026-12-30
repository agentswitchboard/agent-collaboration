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
        let sparse = map_snapshot(
            serde_json::from_value::<AccountRateLimitsUpdatedNotification>(body)
                .unwrap()
                .rate_limits,
            42,
        );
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

fn mapped_limits(limits: Value) -> [ProfileQuotaHealth; 2] {
    let body = json!({"rateLimits":limits}).to_string();
    [
        map_rate_limits_read(
            NullableGetAccountRateLimitsParams::decode_response(body.as_bytes()).unwrap(),
            42,
        )
        .unwrap(),
        map_snapshot(
            serde_json::from_str::<AccountRateLimitsUpdatedNotification>(&body)
                .unwrap()
                .rate_limits,
            42,
        )
        .unwrap(),
    ]
}

#[test]
fn credit_observations_and_workspace_limits_reach_selection() {
    use switchboard_account_contracts::{
        CreditUsagePolicy as Policy, ProfileIneligibilityReason as Reason,
    };
    use switchboard_account_contracts::{HarnessAuthMethod, PersonId, ProfileAdminStatus};
    use switchboard_account_machines::{
        CapacityTier, PrincipalHealth, SelectionCandidate, evaluate_candidate,
    };
    let profile_id = AccountProfileId::new_v7(1, [1; 10]);
    let owner: PersonId = String::from(profile_id).parse().unwrap();
    let verdict = |quota: &ProfileQuotaHealth, policy| {
        let candidate = SelectionCandidate {
            profile_id,
            harness: AccountHarnessKind::Codex,
            label: "quota".to_owned().try_into().unwrap(),
            auth_method: HarnessAuthMethod::OAuth,
            owner_person_id: owner.clone(),
            admin_status: ProfileAdminStatus::Enabled,
            principal: PrincipalHealth::Authenticated,
            runtime_alive: true,
            cooldown_until_ms: None,
            quota_unavailable: false,
            credit_usage_policy: policy,
            weekly_quota_floor_bps: None,
            quota: Some(quota.clone()),
            run_rate: Default::default(),
            load_snapshot: Default::default(),
        };
        evaluate_candidate(AccountHarnessKind::Codex, &candidate, &owner, 42, None)
            .map(|burn| burn.tier)
    };
    let limited = |value| CreditsSummary::Limited {
        balance: CreditBalance::new(value).unwrap(),
    };
    let paid = json!({"hasCredits":true,"unlimited":false,"balance":"58395"});
    for (credits, expected) in [
        (Value::Null, None),
        (
            json!({"hasCredits":false,"unlimited":true}),
            Some(CreditsSummary::Unlimited),
        ),
        (
            json!({"hasCredits":true,"unlimited":false}),
            Some(CreditsSummary::AvailableUnknownBalance),
        ),
        (
            json!({"hasCredits":true,"unlimited":false,"balance":null}),
            Some(CreditsSummary::AvailableUnknownBalance),
        ),
        (
            json!({"hasCredits":false,"unlimited":false}),
            Some(CreditsSummary::None),
        ),
        (
            json!({"hasCredits":false,"unlimited":false,"balance":"1"}),
            Some(CreditsSummary::None),
        ),
        (paid.clone(), Some(limited("58395"))),
    ]
    .into_iter()
    .chain(
        ["0.25", "62500.0000000000000000", "18446744073709551616"].map(|raw| {
            (
                json!({"hasCredits":true,"unlimited":false,"balance":raw}),
                Some(limited(raw)),
            )
        }),
    )
    .chain(
        [
            "", "0", "0.00", "-1", "+1", ".5", "1.", "1e3", "1,000", "1.2.3",
        ]
        .map(|raw| {
            (
                json!({"hasCredits":true,"unlimited":false,"balance":raw}),
                Some(CreditsSummary::None),
            )
        }),
    ) {
        for health in
            mapped_limits(json!({"credits":credits,"rateLimitReachedType":"rate_limit_reached"}))
        {
            assert_eq!(health.credits_availability, expected);
            assert_eq!(
                health.rate_limit_reached_type,
                Some(RateLimitReachedType::OrdinaryQuotaReached)
            );
            if matches!(expected, None | Some(CreditsSummary::None)) {
                assert_eq!(
                    verdict(&health, Policy::Allow),
                    Err(Reason::RateLimitReached)
                );
                assert_eq!(
                    verdict(&health, Policy::Disallow),
                    Err(Reason::RateLimitReached)
                );
            } else {
                assert_eq!(
                    verdict(&health, Policy::Allow),
                    Ok(CapacityTier::CreditReserve)
                );
                assert_eq!(
                    verdict(&health, Policy::Disallow),
                    Err(Reason::CreditsBlockedByPolicy)
                );
            }
        }
    }
    for (kind, expected) in [
        (
            "workspace_owner_usage_limit_reached",
            RateLimitReachedType::AccountQuota,
        ),
        (
            "workspace_member_usage_limit_reached",
            RateLimitReachedType::AccountQuota,
        ),
        (
            "workspace_owner_credits_depleted",
            RateLimitReachedType::SpendLimit,
        ),
        (
            "workspace_member_credits_depleted",
            RateLimitReachedType::SpendLimit,
        ),
    ] {
        for health in mapped_limits(json!({"credits":paid,"rateLimitReachedType":kind})) {
            assert_eq!(health.rate_limit_reached_type, Some(expected));
            assert_eq!(
                verdict(&health, Policy::Allow),
                Err(Reason::RateLimitReached)
            );
        }
    }
    for omitted in mapped_limits(json!({})) {
        assert_eq!(omitted.credits_availability, None);
    }
    let body = json!({"ordinaryUsageAllowed":false,"rateLimits":{"credits":paid}});
    let read = map_rate_limits_read(serde_json::from_value(body).unwrap(), 42).unwrap();
    assert_eq!(
        verdict(&read, Policy::Disallow),
        Err(Reason::CreditsBlockedByPolicy)
    );
    assert_eq!(
        verdict(&read, Policy::Allow),
        Ok(CapacityTier::CreditReserve)
    );
}
