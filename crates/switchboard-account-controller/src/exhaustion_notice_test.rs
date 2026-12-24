#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use switchboard_account_contracts::*;

#[test]
fn exhaustion_identifies_the_owner_and_reports_profile_auth_time_capacity_and_load() {
    let id = AccountProfileId::new_v7(1, [1; 10]);
    let key = String::from(id);
    let episode_id = ExhaustionEpisodeId::new_v7(2, [2; 10]);
    let event_id = AccountRouterHookEventId::new_v7(3, [3; 10]);
    let owner = String::from(AccountProfileId::new_v7(4, [4; 10]));
    for auth_method in [HarnessAuthMethod::OAuth, HarnessAuthMethod::ApiKey] {
        let scope = ExhaustionScope {
            machine_id: key.parse().unwrap(),
            harness: AccountHarnessKind::Codex,
            owner_person_id: owner.parse().unwrap(),
        };
        let load = ProfileLoadSnapshot {
            active_sessions: 2,
            in_flight_reservations: 3,
            five_min_load_units: 4,
            run_rate_bps_per_hour: Some(55),
            ..Default::default()
        };
        let profiles = vec![ProfileExhaustionBreakdown {
            profile_id: id,
            label: ProfileLabel::try_from("alpha".to_owned()).unwrap(),
            owner_person_id: scope.owner_person_id.clone(),
            auth_method,
            credit_policy: CreditUsagePolicy::Disallow,
            credits_summary: CreditsSummary::None,
            credits_blocked_by_policy: false,
            weekly_quota_floor_bps: Some(WeeklyQuotaFloorBps::try_from(1500).unwrap()),
            reason: ProfileIneligibilityReason::BelowWeeklyQuotaFloor,
            load,
            windows: vec![WindowExhaustionSummary {
                kind: QuotaWindowKind::Weekly,
                window_minutes: 10080,
                remaining_percent: 12,
                remaining_bps: 1234,
                resets_at_ms: Some(750005),
                time_until_reset_ms: Some(750000),
            }],
        }];
        let error = SelectionError::NoHealthyProfile {
            per_profile_reasons: Default::default(),
            per_profile_breakdowns: profiles.clone(),
            earliest_reset_at_ms: Some(750005),
            time_until_earliest_reset_ms: Some(750000),
        };
        let event = Event::AllAccountsExhausted {
            event_id,
            episode_id,
            scope: scope.clone(),
            per_profile_breakdowns: profiles,
            load_snapshot: vec![(id, load)],
            earliest_reset_at_ms: Some(750005),
            time_until_earliest_reset_ms: Some(750000),
            affected_sessions: vec![workspace_ids::SessionRef {
                machine_id: scope.machine_id.clone(),
                session_id: "delegate".parse().unwrap(),
            }],
            observed_at_ms: 5,
        };
        let notice = format_exhaustion_notice(&event).unwrap();
        assert_eq!(notice, format_exhaustion_notice(&event).unwrap());
        assert!(
            notice
                .summary_text
                .starts_with(&format_human_exhaustion_refusal(&scope, &error))
        );
        for expected in [
            &String::from(episode_id),
            &format!("owner_person_id={owner}"),
            &format!("auth_method={auth_method:?}"),
            "earliest_reset_at_ms=750005",
            "time_until_earliest_reset_ms=750000 (12m30s)",
            "alpha",
            "BelowWeeklyQuotaFloor",
            "remaining_bps=1234 (12.34%)",
            "window_minutes=10080",
            "reset_at_ms=750005",
            "time_until_reset_ms=750000",
            "active_sessions=2",
            "in_flight_reservations=3",
            "five_min_load_units=4",
            "run_rate_bps_per_hour=55",
            "delegate",
        ] {
            assert!(notice.summary_text.contains(expected), "{expected}");
        }
        assert!(
            format_exhaustion_notice(&Event::PoolRecovered {
                event_id,
                episode_id,
                scope,
                healthy_count: 1,
                observed_at_ms: 6
            })
            .is_none()
        );
    }
}

#[test]
fn only_the_human_refusal_offers_a_paid_credit_command() {
    let id = AccountProfileId::new_v7(1, [1; 10]);
    let scope = ExhaustionScope {
        machine_id: String::from(id).parse().unwrap(),
        harness: AccountHarnessKind::Codex,
        owner_person_id: String::from(id).parse().unwrap(),
    };
    for (credits_summary, expected) in [
        (CreditsSummary::Unlimited, "unlimited credits available"),
        (
            CreditsSummary::AvailableUnknownBalance,
            "credits available (balance hidden)",
        ),
        (
            CreditsSummary::Limited {
                balance: CreditBalance::new("58395").unwrap(),
            },
            "58395 credits available",
        ),
    ] {
        let profiles = vec![ProfileExhaustionBreakdown {
            profile_id: id,
            label: "paid".to_owned().try_into().unwrap(),
            owner_person_id: scope.owner_person_id.clone(),
            auth_method: HarnessAuthMethod::OAuth,
            reason: ProfileIneligibilityReason::CreditsBlockedByPolicy,
            credit_policy: CreditUsagePolicy::Disallow,
            credits_summary,
            credits_blocked_by_policy: true,
            weekly_quota_floor_bps: Some(WeeklyQuotaFloorBps::try_from(500).unwrap()),
            windows: vec![],
            load: Default::default(),
        }];
        let human = format_human_exhaustion_refusal(
            &scope,
            &SelectionError::NoHealthyProfile {
                per_profile_reasons: Default::default(),
                per_profile_breakdowns: profiles.clone(),
                earliest_reset_at_ms: Some(1100),
                time_until_earliest_reset_ms: Some(1000),
            },
        );
        let agent = format_exhaustion_notice(&Event::AllAccountsExhausted {
            event_id: AccountRouterHookEventId::new_v7(2, [2; 10]),
            episode_id: ExhaustionEpisodeId::new_v7(3, [3; 10]),
            scope: scope.clone(),
            per_profile_breakdowns: profiles,
            load_snapshot: vec![],
            earliest_reset_at_ms: Some(1100),
            time_until_earliest_reset_ms: Some(1000),
            affected_sessions: vec![],
            observed_at_ms: 100,
        })
        .unwrap()
        .summary_text;
        for text in [&agent, &human] {
            for fragment in [
                expected,
                "credit_policy=disallow",
                "weekly_quota_floor_bps=500",
                "time_until_earliest_reset_ms=1000",
            ] {
                assert!(text.contains(fragment), "{text}");
            }
        }
        assert!(agent.contains("owner approval required in Switchboard UI or CLI"));
        assert!(!agent.contains("credit-policy"));
        assert!(human.contains(&format!(
            "codex-router harness-account credit-policy {} allow",
            String::from(id)
        )));
    }
}
