//! Session create decodes the Owner's whole membership row before it grants
//! anything (`human-workspace-membership` M3, `data-and-access-spec` DA-R11):
//! a damaged value the state/role/generation projection never read fails the
//! real grant registration as corrupt and commits no session.
use std::sync::Arc;

use central_storage::{CorruptReason, StoreFailure};
use fleet_actor_identity::{
    PendingCreateGrantBinding, PendingRemoteCreateGrants, SessionLookupScope, SessionServiceError,
};
use fleet_identity_protocol::{
    EnrollmentId, HarnessKind, RegisterFleetSession, RegisterMode, SessionCreateGrant,
    SessionCreator, SessionKind,
};
use workspace_ids::MachineId;

use super::fixtures::{SessionStoreFixture, WORKSPACE, id, time, workspace};
use super::owner_create_witness::owner_witness;

const DAMAGES: [(&str, &str); 3] = [
    (
        "UPDATE workspace_members SET removed_at='1970-01-01T00:00:00.000Z' WHERE person_id=?",
        "workspace_members.removal_pair",
    ),
    (
        "UPDATE workspace_members SET removed_by_person_id=person_id WHERE person_id=?",
        "workspace_members.removal_pair",
    ),
    (
        "UPDATE workspace_members SET added_via='migrated' WHERE person_id=?",
        "workspace_members.added_via",
    ),
];

#[tokio::test]
async fn a_damaged_owner_membership_fails_the_grant_registration_loudly() {
    for (damage, column) in DAMAGES {
        // Arrange: a valid Owner grant for Mac B, then one damaged value.
        let mut fixture = SessionStoreFixture::new().await;
        let mac_b: MachineId = id(61).parse().unwrap();
        let enrollment = EnrollmentId::try_from(id(62)).unwrap();
        fixture.add_machine(&mac_b, &enrollment, 63).await;
        fixture.allow(&mac_b, WORKSPACE).await;
        let authority = owner_witness(&fixture).await;
        fixture.execute(damage, &[id(90).as_str()]).await;
        fixture.caller = SessionLookupScope {
            machine_id: mac_b.clone(),
            enrollment_id: enrollment.clone(),
        };
        let connection = fixture.capture_connection(1_000).await;
        let grants = Arc::new(PendingRemoteCreateGrants::new());
        let grant = SessionCreateGrant::from_bytes(&[0x81; 32]);
        let _guard = grants.register(
            &grant,
            PendingCreateGrantBinding {
                execution: fleet_identity_protocol::SessionStartExecution::new(
                    "op-1".into(),
                    "auto".into(),
                    fleet_identity_protocol::RemoteSessionAccess::WorkspaceWrite,
                )
                .unwrap(),
                organization_id: fixture.organization_id().clone(),
                target_machine_id: mac_b,
                target_enrollment_id: enrollment,
                workspace_id: workspace(WORKSPACE),
                agent_program: HarnessKind::Claude,
                authority,
                now: time(1_000),
                expires_at: time(61_000),
            },
        );

        // Act: the target Mac registers under the grant.
        let registered = fixture
            .register_with_grants_on(
                &connection,
                RegisterFleetSession {
                    agent_session_id: "owner-damaged".parse().unwrap(),
                    workspace_id: Some(workspace(WORKSPACE)),
                    agent_program: HarnessKind::Claude,
                    session_kind: SessionKind::Ordinary {},
                    creator: SessionCreator::CentralGrant {
                        grant,
                        execution: fleet_identity_protocol::SessionStartExecution::new(
                            "op-1".into(),
                            "auto".into(),
                            fleet_identity_protocol::RemoteSessionAccess::WorkspaceWrite,
                        )
                        .unwrap(),
                    },
                    mode: RegisterMode::Initial {},
                    title: None,
                    working_folder: None,
                    summary: None,
                },
                2_000,
                grants.as_ref(),
            )
            .await;

        // Assert: corrupt on the damaged column, and no session committed.
        assert!(
            matches!(
                &registered,
                Err(SessionServiceError::Store(StoreFailure::Corrupt {
                    reason: CorruptReason::BadValue { column: found },
                })) if found == column
            ),
            "{damage}: {registered:?}"
        );
        let mut store = fixture.open().await;
        let sessions: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM actor_machine_sessions WHERE current_agent_session_id='owner-damaged'",
        )
        .fetch_one(&mut store)
        .await
        .unwrap();
        assert_eq!(sessions, 0, "{damage}");
    }
}
