#![cfg(test)]

use state_machine_core::StateMachine;
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, CeremonyId, HarnessAuthMethod, PersonId,
    ProfileAdminStatus, ProfileIneligibilityReason, ProfileLabel, ProfileQuotaHealth,
    QuotaUpdateKind, QuotaWindow,
};
use switchboard_account_machines::{
    AccountHealth, AccountHealthAndSelectionMachine, CeremonyAction, CeremonyEvent, CeremonyState,
    HealthEvent, HealthState, OnboardingCeremonyMachine, PrincipalHealth,
    ProfileRuntimeLifecycleMachine, RuntimeEvent, RuntimeState, SelectionCandidate,
    WeightedDeficitSelector, acquire_pinned_profile, evaluate_candidate, select_for_new_session,
};

// No provider discriminant exists for this test adapter. The policy and its
// observations are the full input surface consumed by the pure machines.
struct SixthHarness;

impl SixthHarness {
    fn candidate(&self, owner: &PersonId, index: u8, used: u8) -> SelectionCandidate {
        let mut ceremony = CeremonyState::Idle;
        for (now_ms, action) in [
            (1, CeremonyAction::Start { expires_at_ms: 8 }),
            (2, CeremonyAction::Submit),
            (3, CeremonyAction::Verified),
            (4, CeremonyAction::Saved),
        ] {
            ceremony = OnboardingCeremonyMachine::transition(
                &ceremony,
                CeremonyEvent {
                    ceremony_id: CeremonyId::new_v7(1, [index; 10]),
                    now_ms,
                    action,
                },
            )
            .unwrap()
            .0;
        }
        assert_eq!(ceremony, CeremonyState::Completed);
        let starting = ProfileRuntimeLifecycleMachine::transition(
            &RuntimeState::initial(),
            RuntimeEvent::Spawn { now_ms: 4 },
        )
        .unwrap()
        .0;
        let epoch = starting.current_epoch();
        let runtime =
            ProfileRuntimeLifecycleMachine::transition(&starting, RuntimeEvent::Started { epoch })
                .unwrap()
                .0;
        let health = AccountHealthAndSelectionMachine::transition(
            &AccountHealth::default(),
            HealthEvent::Observe {
                quota: ProfileQuotaHealth {
                    observed_at_ms: 5,
                    ordinary_usage_allowed: Some(true),
                    spend_control_reached: Some(false),
                    windows: vec![QuotaWindow::from_minutes(300, used, None).unwrap()],
                    ..Default::default()
                },
                kind: QuotaUpdateKind::AuthoritativeFull,
            },
        )
        .unwrap()
        .0;
        assert_eq!(health.state, HealthState::Healthy);
        SelectionCandidate {
            profile_id: AccountProfileId::new_v7(1, [index; 10]),
            label: ProfileLabel::try_from(index.to_string()).unwrap(),
            harness: AccountHarnessKind::Codex,
            credit_usage_policy: switchboard_account_contracts::CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            load_snapshot: Default::default(),
            run_rate: Default::default(),
            owner_person_id: owner.clone(),
            auth_method: HarnessAuthMethod::OAuth,
            admin_status: ProfileAdminStatus::Enabled,
            principal: PrincipalHealth::Authenticated,
            runtime_alive: runtime.is_epoch_alive(epoch),
            cooldown_until_ms: None,
            quota_unavailable: false,
            quota: health.quota,
        }
    }
}

#[test]
fn a_sixth_harness_can_balance_without_changing_the_core() {
    let adapter = SixthHarness;
    let owner: PersonId = "00000000-0001-7000-8000-000000000001".parse().unwrap();
    let candidates = [
        adapter.candidate(&owner, 1, 80),
        adapter.candidate(&owner, 2, 10),
    ];
    assert_eq!(
        select_for_new_session(
            candidates[0].harness,
            &candidates,
            owner.clone(),
            6,
            None,
            &mut WeightedDeficitSelector::default()
        ),
        Ok(candidates[1].profile_id)
    );
    assert_eq!(
        acquire_pinned_profile(&candidates[0], owner),
        Ok(candidates[0].profile_id)
    );
}

#[test]
fn a_foreign_owner_is_refused_before_profile_health_for_each_auth_method() {
    let owner: PersonId = "00000000-0001-7000-8000-000000000001".parse().unwrap();
    let other: PersonId = "00000000-0001-7000-8000-000000000002".parse().unwrap();
    let mut candidate = SixthHarness.candidate(&owner, 1, 10);
    candidate.harness = AccountHarnessKind::Claude;
    for method in [
        HarnessAuthMethod::OAuth,
        HarnessAuthMethod::SetupToken,
        HarnessAuthMethod::ApiKey,
    ] {
        candidate.auth_method = method;
        for status in [ProfileAdminStatus::Enabled, ProfileAdminStatus::Disabled] {
            candidate.admin_status = status;
            assert_eq!(
                evaluate_candidate(candidate.harness, &candidate, &other, 6, None),
                Err(ProfileIneligibilityReason::OwnerMismatch),
            );
            assert_eq!(
                acquire_pinned_profile(&candidate, other.clone())
                    .unwrap_err()
                    .reason,
                ProfileIneligibilityReason::OwnerMismatch,
            );
        }
    }
}
