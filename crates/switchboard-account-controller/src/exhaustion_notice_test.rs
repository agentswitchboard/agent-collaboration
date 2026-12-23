#![deny(clippy::wildcard_enum_match_arm)]
use super::*;
use switchboard_account_contracts::*;

#[test]
fn both_scopes_share_exact_time_capacity_and_load_details() {
    let id = AccountProfileId::new_v7(1, [1; 10]);
    let key = String::from(id);
    let episode_id = ExhaustionEpisodeId::new_v7(2, [2; 10]);
    let event_id = AccountRouterHookEventId::new_v7(3, [3; 10]);
    for eligibility in [
        CredentialClass::Personal {
            owner_person_id: key.parse().unwrap(),
        },
        CredentialClass::OrgCommercial {
            organization_id: "org".into(),
            workspace_id: key.parse().unwrap(),
        },
    ] {
        let scope = ExhaustionScope {
            machine_id: key.parse().unwrap(),
            harness: AccountHarnessKind::Codex,
            eligibility,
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
            credential: scope.eligibility.clone(),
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
            &format!("{:?}", scope.eligibility),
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
