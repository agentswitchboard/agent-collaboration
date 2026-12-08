use super::{PendingCreateGrantBinding, PendingRemoteCreateGrants};
use crate::{
    CentralCreateGrantAuthority, CentralCreateGrantConsumer, OwnerCreateWitness,
    ParentAttachmentFence,
};
use central_engine_model::EngineTime;
use fleet_identity_protocol::{EnrollmentId, HarnessKind, OrganizationId, SessionCreateGrant};
use fleet_machine_login::AllowanceGeneration;
use std::sync::Arc;
use workspace_ids::{CentralSessionId, MachineId, SessionId, WorkspaceId};
use workspace_model::workspace_membership::MembershipGeneration;

fn org(suffix: &str) -> OrganizationId {
    OrganizationId::try_from(format!("01960000-0000-7000-8000-0000000000{suffix}")).unwrap()
}

fn machine(suffix: &str) -> MachineId {
    MachineId::try_from(format!("01960000-0000-7000-8000-0000000001{suffix}")).unwrap()
}

fn enrollment(suffix: &str) -> EnrollmentId {
    EnrollmentId::try_from(format!("01960000-0000-7000-8000-0000000002{suffix}")).unwrap()
}

fn workspace(suffix: &str) -> WorkspaceId {
    WorkspaceId::try_from(format!("01960000-0000-7000-8000-0000000003{suffix}")).unwrap()
}

fn central_session(suffix: &str) -> CentralSessionId {
    CentralSessionId::try_from(format!("01960000-0000-7000-8000-0000000004{suffix}")).unwrap()
}

fn time(millis: i64) -> EngineTime {
    EngineTime::from_timestamp_millis(millis).unwrap()
}

fn owner() -> CentralCreateGrantAuthority {
    CentralCreateGrantAuthority::Owner(OwnerCreateWitness {
        person_id: "01960000-0000-7000-8000-000000000501".parse().unwrap(),
        membership_generation: MembershipGeneration::from_stored(1).unwrap(),
        organization_revision: 1,
        person_revision: 1,
        valid_until_ms: fleet_identity_protocol::UnixMillis::try_from(61_000_i64).unwrap(),
        allowance_generation: AllowanceGeneration::from_stored(1).unwrap(),
    })
}

#[test]
fn grant_is_single_use_and_bound_to_org_machine_and_enrollment() {
    let store = Arc::new(PendingRemoteCreateGrants::new());
    let grant = SessionCreateGrant::from_bytes(&[0x11; 32]);
    let _guard = store.register(
        &grant,
        PendingCreateGrantBinding {
            organization_id: org("01"),
            target_machine_id: machine("01"),
            target_enrollment_id: enrollment("01"),
            workspace_id: workspace("01"),
            agent_program: HarnessKind::Claude,
            authority: CentralCreateGrantAuthority::ParentSession {
                parent_central_session_id: central_session("01"),
                parent_attachment: ParentAttachmentFence {
                    machine_id: machine("09"),
                    enrollment_id: enrollment("09"),
                    agent_session_id: SessionId::try_from("parent-1".to_owned()).unwrap(),
                    attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
                },
            },
            now: time(1_000),
            expires_at: time(61_000),
        },
    );

    // Wrong machine/enrollment/org cannot consume or steal the grant.
    assert!(
        store
            .consume_grant(
                &grant,
                &org("01"),
                &machine("02"),
                &enrollment("01"),
                time(2_000)
            )
            .is_none()
    );
    assert!(
        store
            .consume_grant(
                &grant,
                &org("01"),
                &machine("01"),
                &enrollment("02"),
                time(2_000)
            )
            .is_none()
    );
    assert!(
        store
            .consume_grant(
                &grant,
                &org("02"),
                &machine("01"),
                &enrollment("01"),
                time(2_000)
            )
            .is_none()
    );
    assert_eq!(store.pending_count(), 1);

    // Exact target consumes once; replay is refused.
    let consumed = store
        .consume_grant(
            &grant,
            &org("01"),
            &machine("01"),
            &enrollment("01"),
            time(2_000),
        )
        .expect("exact target consumes grant");
    assert_eq!(consumed.workspace_id, workspace("01"));
    assert_eq!(consumed.agent_program, HarnessKind::Claude);
    assert_eq!(store.pending_count(), 0);

    assert!(
        store
            .consume_grant(
                &grant,
                &org("01"),
                &machine("01"),
                &enrollment("01"),
                time(2_001)
            )
            .is_none()
    );
}

#[test]
fn grant_expires_and_guard_drop_cleans_up_unconsumed_entry() {
    let store = Arc::new(PendingRemoteCreateGrants::new());
    let grant_a = SessionCreateGrant::from_bytes(&[0x22; 32]);
    let guard_a = store.register(
        &grant_a,
        PendingCreateGrantBinding {
            organization_id: org("01"),
            target_machine_id: machine("01"),
            target_enrollment_id: enrollment("01"),
            workspace_id: workspace("01"),
            agent_program: HarnessKind::Cursor,
            authority: owner(),
            now: time(1_000),
            expires_at: time(5_000),
        },
    );
    assert_eq!(store.pending_count(), 1);
    drop(guard_a);
    assert_eq!(store.pending_count(), 0);

    let grant_b = SessionCreateGrant::from_bytes(&[0x33; 32]);
    let _guard_b = store.register(
        &grant_b,
        PendingCreateGrantBinding {
            organization_id: org("01"),
            target_machine_id: machine("01"),
            target_enrollment_id: enrollment("01"),
            workspace_id: workspace("01"),
            agent_program: HarnessKind::Cursor,
            authority: owner(),
            now: time(1_000),
            expires_at: time(5_000),
        },
    );
    assert!(
        store
            .consume_grant(
                &grant_b,
                &org("01"),
                &machine("01"),
                &enrollment("01"),
                time(5_000)
            )
            .is_none()
    );
    assert_eq!(store.pending_count(), 0);
}

#[test]
fn settlement_verification_requires_commit_and_exact_identity_match() {
    let store = Arc::new(PendingRemoteCreateGrants::new());
    let grant = SessionCreateGrant::from_bytes(&[0x44; 32]);
    let guard = store.register(
        &grant,
        PendingCreateGrantBinding {
            organization_id: org("01"),
            target_machine_id: machine("01"),
            target_enrollment_id: enrollment("01"),
            workspace_id: workspace("01"),
            agent_program: HarnessKind::Claude,
            authority: owner(),
            now: time(1_000),
            expires_at: time(61_000),
        },
    );
    let central_id: CentralSessionId = "019a0000-0000-7000-8000-0000000000aa".parse().unwrap();
    let other_central_id: CentralSessionId =
        "019a0000-0000-7000-8000-0000000000bb".parse().unwrap();
    let agent_id: SessionId = "agent-sess-1".parse().unwrap();
    let other_agent_id: SessionId = "agent-sess-2".parse().unwrap();

    // Unconsumed grant never verifies.
    assert!(!guard.verify_settled(&central_id, &machine("01"), &agent_id));

    // Consumed grant whose SQL transaction has NOT committed (or rolled back) never verifies.
    let consumed = store
        .consume_grant(
            &grant,
            &org("01"),
            &machine("01"),
            &enrollment("01"),
            time(2_000),
        )
        .expect("consume grant");
    assert!(!guard.verify_settled(&central_id, &machine("01"), &agent_id));

    // Once committed, ONLY the exact (central_session_id, machine_id, agent_session_id) triple verifies.
    consumed
        .settlement
        .record_committed(crate::SettledRemoteCreateGrant {
            central_session_id: central_id.clone(),
            target_machine_id: machine("01"),
            agent_session_id: agent_id.clone(),
        });
    assert!(guard.verify_settled(&central_id, &machine("01"), &agent_id));
    assert!(!guard.verify_settled(&other_central_id, &machine("01"), &agent_id));
    assert!(!guard.verify_settled(&central_id, &machine("02"), &agent_id));
    assert!(!guard.verify_settled(&central_id, &machine("01"), &other_agent_id));
}
