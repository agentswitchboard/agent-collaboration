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
        let error = SelectionError::from_breakdowns(profiles.clone(), Some(750005), 5);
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
            "weekly quota floor",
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
fn paid_credit_refusals_keep_usage_details_without_commands_or_profile_ids() {
    let id = AccountProfileId::new_v7(1, [1; 10]);
    let scope = ExhaustionScope {
        machine_id: String::from(AccountProfileId::new_v7(2, [3; 10]))
            .parse()
            .unwrap(),
        harness: AccountHarnessKind::Codex,
        owner_person_id: String::from(AccountProfileId::new_v7(2, [4; 10]))
            .parse()
            .unwrap(),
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
            &SelectionError::from_breakdowns(profiles.clone(), Some(1100), 100),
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
        for text in [&agent, &human] {
            assert!(text.contains("Ask the owner to allow credits"));
            assert!(!text.contains("credit-policy") && !text.contains(&String::from(id)));
        }
    }
}

#[test]
fn only_nonempty_allowance_failures_describe_an_exhausted_pool() {
    use ProfileIneligibilityReason as R;
    let id = |seed| AccountProfileId::new_v7(1, [seed; 10]);
    let scope = ExhaustionScope {
        machine_id: String::from(id(3)).parse().unwrap(),
        owner_person_id: String::from(id(4)).parse().unwrap(),
        harness: AccountHarnessKind::Claude,
    };
    let row = |seed, reason| ProfileExhaustionBreakdown {
        profile_id: id(seed),
        label: format!("profile-{seed}").try_into().unwrap(),
        owner_person_id: scope.owner_person_id.clone(),
        auth_method: HarnessAuthMethod::OAuth,
        credit_policy: CreditUsagePolicy::Disallow,
        credits_summary: CreditsSummary::None,
        credits_blocked_by_policy: reason == R::CreditsBlockedByPolicy,
        weekly_quota_floor_bps: None,
        reason,
        load: Default::default(),
        windows: vec![],
    };
    let large = SelectionError::from_breakdowns(
        (1..=80).map(|n| row(n, R::ReauthRequired)).collect(),
        None,
        0,
    );
    let bounded = format_human_exhaustion_refusal(&scope, &large);
    assert!(
        bounded.len() <= 4096
            && bounded.contains("sign in again")
            && bounded.ends_with("remaining accounts.")
    );
    let excluded = [
        R::Disabled,
        R::Draining,
        R::Retired,
        R::OwnerMismatch,
        R::HarnessMismatch,
    ];
    let unavailable = [
        R::SignedOut,
        R::PrincipalMismatch,
        R::ReauthRequired,
        R::AuthUnavailable,
        R::QuotaUnavailable,
        R::RuntimeUnhealthy,
    ];
    let allowance = [
        R::OrdinaryUsageDisallowed,
        R::SpendControlReached,
        R::RateLimitReached,
        R::BucketExhausted,
        R::CooldownActive,
        R::BelowWeeklyQuotaFloor,
        R::CreditsBlockedByPolicy,
    ];
    for reason in excluded.into_iter().chain(unavailable).chain(allowance) {
        let pinned = switchboard_account_machines::PinnedProfileError {
            profile_id: id(1),
            reason,
        };
        let message = pinned.to_string();
        assert!(message.contains(&format!("{reason:?}")));
        assert_eq!(
            message.starts_with("Pinned account exhausted"),
            allowance.contains(&reason)
        );
        for sibling in [false, true] {
            let mut rows = vec![row(1, reason)];
            if sibling {
                rows.push(row(2, R::RateLimitReached));
            }
            let error = SelectionError::from_breakdowns(rows, None, 0);
            let exhausted = allowance.contains(&reason) || (sibling && excluded.contains(&reason));
            if let SelectionError::Exhausted(pool) = &error {
                assert_eq!(
                    pool.blocked_accounts().count(),
                    usize::from(sibling) + usize::from(allowance.contains(&reason))
                );
            }
            let text = format_human_exhaustion_refusal(&scope, &error);
            assert_eq!(
                matches!(error, SelectionError::Exhausted(_)),
                exhausted,
                "{reason:?}"
            );
            assert_eq!(text.contains("All accounts exhausted"), exhausted);
            assert_eq!(text.starts_with("No account can be used now"), !exhausted);
            if !exhausted {
                assert!(
                    text.contains("profile-1")
                        && !text.contains("reason=")
                        && !text.contains("profile_id="),
                    "{text}"
                );
            }
        }
    }
    let none = SelectionError::from_breakdowns(vec![], None, 0);
    assert!(matches!(none, SelectionError::NoneAvailable(_)));
    let text = format_human_exhaustion_refusal(&scope, &none);
    let program = scope.harness.display_name();
    for part in [
        format!("No {program} account is added or signed in."),
        "in Switchboard on the Machines page".to_owned(),
    ] {
        assert!(text.contains(&part), "{text}");
    }
}

#[test]
fn pinned_notice_explains_headroom_without_disclosing_the_login() {
    let key = String::from(AccountProfileId::new_v7(1, [1; 10]));
    for label in [
        "person@example.invalid",
        "Bearer secret",
        "/private/account",
        "sk-secret",
    ] {
        let notice = format_exhaustion_notice(&Event::SessionPinnedAccountExhausted {
            event_id: AccountRouterHookEventId::new_v7(1, [2; 10]),
            harness: AccountHarnessKind::Claude,
            session: workspace_ids::SessionRef {
                machine_id: key.parse().unwrap(),
                session_id: "active".parse().unwrap(),
            },
            owner_person_id: key.parse().unwrap(),
            label: ProfileLabel::try_from(label.to_owned()).unwrap(),
            profile_id: AccountProfileId::new_v7(1, [3; 10]),
            reason: ProfileIneligibilityReason::CreditsBlockedByPolicy,
            load_snapshot: Default::default(),
            reset_at_ms: Some(90001),
            time_until_reset_ms: Some(90000),
            failover_headroom_available: true,
            available_siblings: 1,
            observed_at_ms: 1,
        })
        .unwrap();
        for part in [
            "Claude",
            "CreditsBlockedByPolicy",
            "90001",
            "1m30s",
            "available_siblings=1",
            "private",
        ] {
            assert!(notice.summary_text.contains(part), "{part}");
        }
        assert!(!notice.summary_text.contains(label));
    }
}
