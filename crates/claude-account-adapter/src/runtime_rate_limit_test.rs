use super::*;
use switchboard_account_contracts::QuotaWindowKind;

#[test]
fn a_rejected_weekly_status_exhausts_the_weekly_window_until_its_reset() {
    let health = parse_claude_rate_limit_info(
        br#"{"status":"rejected","resetsAt":1900000000,"rateLimitType":"seven_day","utilization":1.0,"overageStatus":"rejected"}"#,
        7,
    )
    .unwrap();
    assert_eq!(health.observed_at_ms, 7);
    assert_eq!(health.ordinary_usage_allowed, Some(false));
    assert_eq!(
        health.rate_limit_reached_type,
        Some(RateLimitReachedType::WeeklyWindow)
    );
    let [weekly] = health.windows.as_slice() else {
        panic!("one window expected: {:?}", health.windows)
    };
    assert_eq!(weekly.kind, QuotaWindowKind::Weekly);
    assert!(weekly.exhausted());
    assert_eq!(weekly.resets_at_ms, Some(1_900_000_000_000));
}

#[test]
fn a_rejected_five_hour_status_exhausts_the_short_window() {
    let health = parse_claude_rate_limit_info(
        br#"{"status":"rejected","resetsAt":60,"rateLimitType":"five_hour"}"#,
        1,
    )
    .unwrap();
    assert_eq!(
        health.rate_limit_reached_type,
        Some(RateLimitReachedType::ShortWindow)
    );
    assert_eq!(health.windows[0].window_minutes, 300);
    assert_eq!(health.windows[0].resets_at_ms, Some(60_000));
}

#[test]
fn a_model_scoped_rejection_exhausts_only_its_bucket() {
    let health = parse_claude_rate_limit_info(
        br#"{"status":"rejected","resetsAt":60,"rateLimitType":"seven_day_opus"}"#,
        1,
    )
    .unwrap();
    assert!(health.windows.is_empty());
    assert_eq!(health.ordinary_usage_allowed, None);
    assert!(health.buckets["seven_day_opus"].exhausted());
    assert_eq!(health.buckets["seven_day_opus"].resets_at_ms, Some(60_000));
    assert_eq!(health.rate_limit_reached_type, None);
    assert_eq!(health.reset_at_ms, None);
}

#[test]
fn overage_and_untyped_rejections_block_the_profile_without_a_window() {
    for (payload, kind, spend) in [
        (
            &br#"{"status":"rejected","rateLimitType":"overage"}"#[..],
            RateLimitReachedType::SpendLimit,
            Some(true),
        ),
        (
            &br#"{"status":"rejected"}"#[..],
            RateLimitReachedType::AccountQuota,
            Some(false),
        ),
    ] {
        let health = parse_claude_rate_limit_info(payload, 1).unwrap();
        assert_eq!(health.ordinary_usage_allowed, Some(false));
        assert_eq!(health.rate_limit_reached_type, Some(kind));
        assert_eq!(health.spend_control_reached, spend);
        assert!(health.windows.is_empty());
    }
}

#[test]
fn an_allowed_status_is_only_a_usage_hint() {
    for payload in [
        &br#"{"status":"allowed","resetsAt":60,"rateLimitType":"five_hour"}"#[..],
        &br#"{"status":"allowed_warning","rateLimitType":"seven_day","utilization":0.9}"#[..],
    ] {
        let health = parse_claude_rate_limit_info(payload, 3).unwrap();
        assert_eq!(health.ordinary_usage_allowed, Some(true));
        assert_eq!(health.rate_limit_reached_type, None);
        assert!(health.windows.is_empty());
        assert!(health.buckets.is_empty());
    }
}

#[test]
fn malformed_statuses_are_refused_rather_than_coerced() {
    for payload in [
        &b"not json"[..],
        br#"{"resetsAt":60}"#,
        br#"{"status":"throttled"}"#,
        br#"{"status":"rejected","rateLimitType":"fortnight"}"#,
        br#"{"status":"rejected","resetsAt":-1}"#,
        br#"{"status":"rejected","resetsAt":9223372036854775807}"#,
    ] {
        assert!(
            matches!(
                parse_claude_rate_limit_info(payload, 1),
                Err(Error::MalformedUsage { .. })
            ),
            "{}",
            String::from_utf8_lossy(payload)
        );
    }
}

#[test]
fn a_usage_update_carries_its_rate_limit_status_under_the_claude_meta_key() {
    let rejected = r#"{"used":1200,"size":200000,"_meta":{"_claude/rateLimit":{"status":"rejected","rateLimitType":"five_hour","resetsAt":60}}}"#;
    let health = parse_claude_usage_update_rate_limit(rejected, 5)
        .unwrap()
        .unwrap();
    assert_eq!(health.observed_at_ms, 5);
    assert_eq!(
        health.rate_limit_reached_type,
        Some(RateLimitReachedType::ShortWindow)
    );
    assert_eq!(health.windows[0].resets_at_ms, Some(60_000));
    for silent in [
        r#"{"used":1200,"size":200000}"#,
        r#"{"used":1,"_meta":{"other":{"status":"rejected"}}}"#,
    ] {
        assert_eq!(
            parse_claude_usage_update_rate_limit(silent, 5).unwrap(),
            None
        );
    }
    for malformed in [
        "not json",
        r#"{"_meta":{"_claude/rateLimit":{"status":"throttled"}}}"#,
    ] {
        assert!(matches!(
            parse_claude_usage_update_rate_limit(malformed, 5),
            Err(Error::MalformedUsage { .. })
        ));
    }
}

mod selection {
    //! Rejections through actual candidate selection, at the injected instant.
    use super::*;
    use switchboard_account_contracts::{
        AccountHarnessKind, AccountProfileId, HarnessAuthMethod, PersonId, ProfileAdminStatus,
        ProfileIneligibilityReason as Reason, ProfileLabel,
    };
    use switchboard_account_machines::{
        PrincipalHealth, SelectionCandidate, SelectionError, WeightedDeficitSelector,
        select_for_new_session,
    };

    fn owner() -> PersonId {
        String::from(AccountProfileId::new_v7(9, [9; 10]))
            .parse()
            .unwrap()
    }

    fn candidate(index: u8, quota: Option<ProfileQuotaHealth>) -> SelectionCandidate {
        SelectionCandidate {
            profile_id: AccountProfileId::new_v7(u64::from(index), [index; 10]),
            harness: AccountHarnessKind::Claude,
            label: ProfileLabel::try_from(format!("P{index}")).unwrap(),
            credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            load_snapshot: Default::default(),
            run_rate: Default::default(),
            owner_person_id: owner(),
            auth_method: HarnessAuthMethod::OAuth,
            admin_status: ProfileAdminStatus::Enabled,
            principal: PrincipalHealth::Authenticated,
            runtime_alive: true,
            cooldown_until_ms: None,
            quota_unavailable: false,
            quota,
        }
    }

    fn usage(payload: serde_json::Value) -> ProfileQuotaHealth {
        let text = serde_json::json!({"_meta":{"_claude/rateLimit":payload}}).to_string();
        parse_claude_usage_update_rate_limit(&text, 1)
            .unwrap()
            .unwrap()
    }
    fn blocked(health: &ProfileQuotaHealth, model: Option<&str>, at: i64) -> bool {
        switchboard_account_machines::pinned_model_credits_blocked(
            &candidate(1, Some(health.clone())),
            at,
            live_model_limit(model),
        )
    }

    #[test]
    fn sdk_usage_keeps_model_limits_separate_until_their_reset() {
        use serde_json::json;
        use switchboard_account_contracts::{CreditsSummary, PinnedModelLimit, QuotaUpdateKind};
        use switchboard_account_machines::{merge_quota_health, pinned_model_credits_blocked};
        for (kind, model) in [
            ("seven_day_opus", "opus"),
            ("seven_day_overage_included", "fable"),
        ] {
            let event = usage(
                json!({"status":"allowed","rateLimitType":kind,"isUsingOverage":true,"resetsAt":60}),
            );
            let ordinary = usage(
                json!({"status":"allowed","rateLimitType":"seven_day_sonnet","isUsingOverage":false}),
            );
            let (merged, _) =
                merge_quota_health(Some(&event), &ordinary, QuotaUpdateKind::SparseIncremental);
            for name in [None, Some("default"), Some(model)] {
                assert!(blocked(&merged, name, 59_999));
                assert!(!blocked(&merged, name, 60_000));
            }
            for name in ["sonnet", "haiku"] {
                assert!(!blocked(&merged, Some(name), 2));
            }
            assert!(!pinned_model_credits_blocked(
                &candidate(1, Some(merged)),
                2,
                PinnedModelLimit::WindowsOnly
            ));
        }
        let rejected = usage(json!({"status":"allowed","overageStatus":"rejected"}));
        assert_eq!(rejected.credits_in_use, Some(false));
        assert_eq!(rejected.credits_availability, Some(CreditsSummary::None));
        for status in ["allowed", "allowed_warning"] {
            let event = usage(json!({"status":"allowed","overageStatus":status}));
            assert_eq!(event.credits_in_use, None);
            assert_eq!(
                event.credits_availability,
                Some(CreditsSummary::AvailableUnknownBalance)
            );
        }
        for previous in [
            json!({"status":"rejected","rateLimitType":"overage"}),
            json!({"status":"rejected"}),
        ] {
            let old = usage(previous);
            let paid =
                usage(json!({"status":"allowed","overageInUse":true,"rateLimitType":"five_hour"}));
            let (merged, _) =
                merge_quota_health(Some(&old), &paid, QuotaUpdateKind::SparseIncremental);
            assert!(blocked(&merged, Some("sonnet"), 2));
            assert!(!blocked(&merged, None, 18_000_001));
        }
    }

    #[test]
    fn generated_sdk_usage_in_use_refuses_disallowed_credits_with_a_future_reset() {
        use hegel::generators as gs;
        use serde_json::json;
        use switchboard_account_machines::pinned_model_credits_blocked;
        let mut reached = std::collections::BTreeSet::new();
        hegel::Hegel::new(|case|{
            let kinds=[None,Some("five_hour"),Some("seven_day"),Some("seven_day_opus"),Some("seven_day_sonnet"),Some("seven_day_overage_included"),Some("overage"),Some("future")];
            let kind=kinds[case.draw(gs::integers::<usize>().max_value(7))];
            let status=["allowed","allowed_warning","rejected"][case.draw(gs::integers::<usize>().max_value(2))];
            let overage=[None,Some("allowed"),Some("allowed_warning"),Some("rejected"),Some("future")][case.draw(gs::integers::<usize>().max_value(4))];
            let flags=[None,Some(true),Some(false)];
            let first=flags[case.draw(gs::integers::<usize>().max_value(2))];
            let second=flags[case.draw(gs::integers::<usize>().max_value(2))];
            let reset=case.draw(gs::integers::<u32>());
            let at=case.draw(gs::booleans()).then_some(reset);
            let payload=json!({"status":status,"rateLimitType":kind,"resetsAt":at,"overageStatus":overage,"overageResetsAt":reset,"isUsingOverage":first,"overageInUse":second});
            let text=json!({"_meta":{"_claude/rateLimit":payload}}).to_string();
            let result=parse_claude_usage_update_rate_limit(&text,1);
            if first!=Some(true) && second!=Some(true){return;}
            let health=result.unwrap().unwrap();
            let end=match kind{
                Some("five_hour")=>at.map_or(18_000_001,|s|i64::from(s)*1000),
                Some("seven_day"|"seven_day_opus"|"seven_day_sonnet"|"seven_day_overage_included")=>at.map_or(604_800_001,|s|i64::from(s)*1000),
                _=>18_000_001,
            };
            assert_eq!(blocked(&health,None,1),end>1);
            assert!(!blocked(&health,None,end.max(1)));
            let mut allowed=candidate(1,Some(health));
            allowed.credit_usage_policy=switchboard_account_contracts::CreditUsagePolicy::Allow;
            assert!(!pinned_model_credits_blocked(&allowed,1,live_model_limit(None)));
            if end>1{reached.insert(kind);}
        }).settings(hegel::Settings::new().test_cases(1000)).run();
        assert_eq!(reached.len(), 8);
    }

    fn select(
        candidates: &[SelectionCandidate],
        now_ms: i64,
        model: Option<&str>,
    ) -> Result<AccountProfileId, SelectionError> {
        select_for_new_session(
            AccountHarnessKind::Claude,
            candidates,
            owner(),
            now_ms,
            model.and_then(claude_model_limit_id),
            &mut WeightedDeficitSelector::default(),
        )
    }

    fn refusal(result: Result<AccountProfileId, SelectionError>, id: AccountProfileId) -> Reason {
        let Err(SelectionError::NoHealthyProfile {
            per_profile_reasons,
            ..
        }) = result
        else {
            panic!("expected a refusal, got {result:?}")
        };
        per_profile_reasons[&id]
    }

    #[test]
    fn an_untyped_or_overage_timed_rejection_releases_at_its_exact_reset() {
        for (payload, expected) in [
            (
                &br#"{"status":"rejected","resetsAt":60}"#[..],
                Reason::RateLimitReached,
            ),
            (
                &br#"{"status":"rejected","overageResetsAt":60,"rateLimitType":"overage"}"#[..],
                Reason::SpendControlReached,
            ),
        ] {
            let health = parse_claude_rate_limit_info(payload, 1).unwrap();
            assert!(health.windows.is_empty());
            assert_eq!(health.reset_at_ms, Some(60_000));
            let p1 = candidate(1, Some(health));
            let id = p1.profile_id;
            let pool = [p1];
            assert_eq!(refusal(select(&pool, 59_999, None), id), expected);
            for now_ms in [60_000, 60_001] {
                assert_eq!(select(&pool, now_ms, None).unwrap(), id, "at {now_ms}");
            }
        }
    }

    #[test]
    fn a_rejected_model_limit_refuses_only_that_model_until_its_reset() {
        let rejected = parse_claude_rate_limit_info(
            br#"{"status":"rejected","resetsAt":60,"rateLimitType":"seven_day_opus"}"#,
            1,
        )
        .unwrap();
        let p1 = candidate(1, Some(rejected));
        let p2 = candidate(2, None);
        let (first, second) = (p1.profile_id, p2.profile_id);
        let alone = [p1.clone()];
        assert_eq!(
            refusal(select(&alone, 1_000, Some("claude-opus-4-6")), first),
            Reason::BucketExhausted
        );
        assert_eq!(
            select(&[p1, p2], 1_000, Some("claude-opus-4-6")).unwrap(),
            second
        );
        for other in [Some("claude-sonnet-4-6"), Some("claude-haiku-4-5"), None] {
            assert_eq!(select(&alone, 1_000, other).unwrap(), first, "{other:?}");
        }
        assert_eq!(
            select(&alone, 60_000, Some("claude-opus-4-6")).unwrap(),
            first
        );
    }

    #[test]
    fn each_claude_model_draws_on_its_family_limit() {
        for (model, limit) in [
            ("claude-opus-4-6", Some("seven_day_opus")),
            ("Opus", Some("seven_day_opus")),
            ("claude-sonnet-4-6", Some("seven_day_sonnet")),
            ("claude-haiku-4-5", None),
            ("default", None),
        ] {
            assert_eq!(claude_model_limit_id(model), limit, "{model}");
        }
    }
}
