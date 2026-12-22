#![cfg(test)]

use state_machine_core::StateMachine;
use switchboard_account_contracts::{
    AccountProfileId, CeremonyId, CredentialClass, FailoverPolicyMode, PersonId,
    ProfileAdminStatus, ProfileIneligibilityReason, ProfileQuotaHealth, ProviderPolicyDescriptor,
    QuotaUpdateKind, QuotaWindow,
};
use switchboard_account_machines::{
    AccountHealth, AccountHealthAndSelectionMachine, CeremonyAction, CeremonyEvent, CeremonyState,
    ExtensionProjection, HealthEvent, HealthState, OnboardingCeremonyMachine, PrincipalHealth,
    ProfileRuntimeLifecycleMachine, ProjectionEvent, RuntimeEvent, RuntimeState,
    SelectionCandidate, SelectionError, WorkspaceExtensionProjectionMachine,
    acquire_pinned_profile, select_for_new_session,
};

// No provider discriminant exists for this test adapter. The policy and its
// observations are the full input surface consumed by the pure machines.
struct SixthHarness;

impl SixthHarness {
    fn policy(&self, failover_mode: FailoverPolicyMode) -> ProviderPolicyDescriptor {
        ProviderPolicyDescriptor {
            failover_mode,
            supports_quota_telemetry: true,
            supports_device_code_onboarding: true,
            supports_extension_projection: true,
        }
    }

    fn candidate(&self, owner: &PersonId, index: u8, used: u8) -> SelectionCandidate {
        let mut ceremony = CeremonyState::Idle;
        for (now_ms, action) in [
            (1, CeremonyAction::Start { expires_at_ms: 8 }),
            (2, CeremonyAction::Submit),
            (3, CeremonyAction::Verified),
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
                    primary: Some(QuotaWindow::new(used, None, None).unwrap()),
                    ..Default::default()
                },
                kind: QuotaUpdateKind::AuthoritativeFull,
            },
        )
        .unwrap()
        .0;
        assert_eq!(health.state, HealthState::Healthy);
        let apply = ProjectionEvent::ApplyBundle(7, "bundle".into());
        let (syncing, writes) = WorkspaceExtensionProjectionMachine::transition(
            &ExtensionProjection::Unprojected,
            apply.clone(),
        )
        .unwrap();
        assert_eq!(writes.len(), 1);
        let projected = WorkspaceExtensionProjectionMachine::transition(
            &syncing,
            ProjectionEvent::Observed {
                revision: 7,
                digest: "bundle".into(),
            },
        )
        .unwrap()
        .0;
        assert!(matches!(
            projected,
            ExtensionProjection::Projected { revision: 7, .. }
        ));
        assert_eq!(
            WorkspaceExtensionProjectionMachine::transition(&projected, apply),
            Ok((projected, vec![]))
        );
        SelectionCandidate {
            profile_id: AccountProfileId::new_v7(1, [index; 10]),
            credential: CredentialClass::Personal {
                owner_person_id: owner.clone(),
            },
            admin_status: ProfileAdminStatus::Enabled,
            principal: PrincipalHealth::Authenticated,
            runtime_alive: runtime.is_epoch_alive(epoch),
            cooldown_until_ms: None,
            quota: health.quota,
        }
    }
}

#[test]
fn a_sixth_harness_can_change_policy_without_changing_the_core() {
    let adapter = SixthHarness;
    let owner: PersonId = "00000000-0001-7000-8000-000000000001".parse().unwrap();
    let candidates = [
        adapter.candidate(&owner, 1, 80),
        adapter.candidate(&owner, 2, 10),
    ];
    let select =
        |mode| select_for_new_session(&adapter.policy(mode), &candidates, owner.clone(), 6, None);
    assert_eq!(
        select(FailoverPolicyMode::MultiAccountFailover),
        Ok(candidates[1].profile_id)
    );
    assert_eq!(
        select(FailoverPolicyMode::SingleAccountOnly),
        Err(SelectionError::NoHealthyProfile {
            per_profile_reasons: candidates
                .iter()
                .map(|candidate| (
                    candidate.profile_id,
                    ProfileIneligibilityReason::SingleAccountRotationForbidden
                ))
                .collect()
        })
    );
    assert_eq!(
        acquire_pinned_profile(&candidates[0], owner),
        Ok(candidates[0].profile_id)
    );
}
