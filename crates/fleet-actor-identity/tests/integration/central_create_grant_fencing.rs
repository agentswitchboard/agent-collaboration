//! SQLite-backed Central grant consumption, single-use replay rejection, cross-workspace
//! bilateral collaboration checks, and Lane 3 old-host fencing invariants.

use std::sync::Arc;

use fleet_actor_identity::{
    CentralCreateGrantAuthority, PendingCreateGrantBinding, PendingRemoteCreateGrants,
    RemoteCreateAuthorizationRefusal, SessionCallOutcome, SessionLookupScope,
};
use fleet_identity_protocol::{
    EnrollmentId, HarnessKind, PresentedSessionSecret, RegisterFleetSession,
    RegisterFleetSessionReply, RegisterMode, RegisterSessionRefusal, SessionCreateGrant,
    SessionCreator, SessionKind,
};
use workspace_ids::{MachineId, WorkspaceId};

use super::fixtures::{
    Operation, SessionStoreFixture, WORKSPACE, id, register, registered, time, workspace,
};
use super::owner_create_witness::owner_witness;

fn grant_request(
    agent_session_id: &str,
    workspace_id: WorkspaceId,
    agent_program: HarnessKind,
    session_kind: SessionKind,
    grant: SessionCreateGrant,
    mode: RegisterMode,
) -> RegisterFleetSession {
    RegisterFleetSession {
        agent_session_id: agent_session_id.parse().unwrap(),
        workspace_id: Some(workspace_id),
        agent_program,
        session_kind,
        creator: SessionCreator::CentralGrant { grant },
        mode,
        title: None,
    }
}

#[tokio::test]
async fn owner_grant_is_single_use_create_only_and_bound_to_target_machine() {
    let mut fixture = SessionStoreFixture::new().await;
    let mac_b: MachineId = id(21).parse().unwrap();
    let enr_b = EnrollmentId::try_from(id(22)).unwrap();
    fixture.add_machine(&mac_b, &enr_b, 23).await;
    fixture.allow(&mac_b, WORKSPACE).await;

    let mac_a_conn = fixture.capture_connection(1_000).await;
    fixture.caller = SessionLookupScope {
        machine_id: mac_b.clone(),
        enrollment_id: enr_b.clone(),
    };
    let mac_b_conn = fixture.capture_connection(1_000).await;

    let grants = Arc::new(PendingRemoteCreateGrants::new());
    let grant = SessionCreateGrant::from_bytes(&[0x51; 32]);
    let _guard = grants.register(
        &grant,
        PendingCreateGrantBinding {
            organization_id: fixture.organization_id().clone(),
            target_machine_id: mac_b.clone(),
            target_enrollment_id: enr_b.clone(),
            workspace_id: workspace(WORKSPACE),
            agent_program: HarnessKind::Claude,
            authority: owner_witness(&fixture).await,
            now: time(1_000),
            expires_at: time(61_000),
        },
    );

    // CrashRecovery with CentralGrant is refused (create-only).
    let crash = fixture
        .register_with_grants_on(
            &mac_b_conn,
            grant_request(
                "owner-crash",
                workspace(WORKSPACE),
                HarnessKind::Claude,
                SessionKind::Ordinary {},
                grant.clone(),
                RegisterMode::CrashRecovery {},
            ),
            2_000,
            grants.as_ref(),
        )
        .await
        .unwrap();
    assert_eq!(
        crash,
        SessionCallOutcome::Answered(RegisterFleetSessionReply::Refused {
            reason: RegisterSessionRefusal::CreatorNotAllowed {},
        })
    );

    // Wrong machine (Mac A presenting Mac B's grant) is refused without consuming the grant.
    let wrong_mac = fixture
        .register_with_grants_on(
            &mac_a_conn,
            grant_request(
                "owner-wrong-mac",
                workspace(WORKSPACE),
                HarnessKind::Claude,
                SessionKind::Ordinary {},
                grant.clone(),
                RegisterMode::Initial {},
            ),
            2_000,
            grants.as_ref(),
        )
        .await
        .unwrap();
    assert_eq!(
        wrong_mac,
        SessionCallOutcome::Answered(RegisterFleetSessionReply::WrongSecret {})
    );

    // Exact target Mac B consumes once and registers Ordinary session.
    let ok = fixture
        .register_with_grants_on(
            &mac_b_conn,
            grant_request(
                "owner-remote-1",
                workspace(WORKSPACE),
                HarnessKind::Claude,
                SessionKind::Ordinary {},
                grant.clone(),
                RegisterMode::Initial {},
            ),
            2_000,
            grants.as_ref(),
        )
        .await
        .unwrap();
    let SessionCallOutcome::Answered(RegisterFleetSessionReply::Registered {
        central_session_id,
        address,
        ..
    }) = ok
    else {
        panic!("expected Registered reply, got {ok:?}");
    };
    assert!(
        _guard.verify_settled(&central_session_id, &mac_b, &address.session_id),
        "committed grant registration must verify against exact committed session identity"
    );
    let wrong_session: workspace_ids::SessionId = "other-agent-session".parse().unwrap();
    assert!(
        !_guard.verify_settled(&central_session_id, &mac_b, &wrong_session),
        "mismatched agent session ID must not verify against grant guard"
    );
    assert!(
        !_guard.verify_settled(
            &central_session_id,
            mac_a_conn.machine_id(),
            &address.session_id
        ),
        "mismatched target machine ID must not verify against grant guard"
    );

    // Replay of consumed grant is refused with WrongSecret.
    let replay = fixture
        .register_with_grants_on(
            &mac_b_conn,
            grant_request(
                "owner-remote-replay",
                workspace(WORKSPACE),
                HarnessKind::Claude,
                SessionKind::Ordinary {},
                grant,
                RegisterMode::Initial {},
            ),
            2_001,
            grants.as_ref(),
        )
        .await
        .unwrap();
    assert_eq!(
        replay,
        SessionCallOutcome::Answered(RegisterFleetSessionReply::WrongSecret {})
    );
}

#[tokio::test]
async fn parent_grant_enforces_old_host_fencing_and_cross_workspace_collaboration() {
    let mut fixture = SessionStoreFixture::new().await;
    let mac_a = fixture.caller.machine_id.clone();
    let enr_a = fixture.caller.enrollment_id.clone();
    let mac_a_conn = fixture.capture_connection(1_000).await;

    let mac_b: MachineId = id(31).parse().unwrap();
    let enr_b = EnrollmentId::try_from(id(32)).unwrap();
    fixture.add_machine(&mac_b, &enr_b, 33).await;
    fixture.allow(&mac_b, WORKSPACE).await;
    let other_ws: u16 = 801;
    fixture.add_workspace(other_ws, "active").await;
    fixture.allow(&mac_b, other_ws).await;

    // Register Parent session on Mac A in WORKSPACE.
    let (parent_id, parent_secret) = registered(
        fixture
            .apply(Operation::Register(register("parent-on-a")), 1_000)
            .await
            .unwrap(),
    );

    // Cross-workspace delegate without bilateral collaboration is refused at precheck.
    let precheck_no_collab = fixture
        .authorize_parent_remote_create_on(
            &mac_a_conn,
            &parent_id,
            &PresentedSessionSecret::Secret {
                secret: parent_secret.clone(),
            },
            &mac_b,
            Some(workspace(other_ws)),
            1_500,
        )
        .await
        .unwrap();
    assert_eq!(
        precheck_no_collab,
        Err(RemoteCreateAuthorizationRefusal::WorkspaceCollaborationRequired)
    );

    // Enable bilateral collaboration -> precheck succeeds and captures exact parent attachment.
    fixture.collaborate(WORKSPACE, other_ws, "active").await;
    let authorized = fixture
        .authorize_parent_remote_create_on(
            &mac_a_conn,
            &parent_id,
            &PresentedSessionSecret::Secret {
                secret: parent_secret.clone(),
            },
            &mac_b,
            Some(workspace(other_ws)),
            1_600,
        )
        .await
        .unwrap()
        .expect("authorized after bilateral collaboration");
    assert_eq!(authorized.parent_attachment.machine_id, mac_a);
    assert_eq!(authorized.parent_attachment.enrollment_id, enr_a);
    assert_eq!(
        authorized.parent_attachment.agent_session_id.as_str(),
        "parent-on-a"
    );

    // Capture Mac B connection.
    fixture.caller = SessionLookupScope {
        machine_id: mac_b.clone(),
        enrollment_id: enr_b.clone(),
    };
    let mac_b_conn = fixture.capture_connection(2_000).await;

    let grants = Arc::new(PendingRemoteCreateGrants::new());

    // Register Delegate successfully on Mac B in other_ws.
    let ok_grant = SessionCreateGrant::from_bytes(&[0x61; 32]);
    let _g1 = grants.register(
        &ok_grant,
        PendingCreateGrantBinding {
            organization_id: fixture.organization_id().clone(),
            target_machine_id: mac_b.clone(),
            target_enrollment_id: enr_b.clone(),
            workspace_id: workspace(other_ws),
            agent_program: HarnessKind::Claude,
            authority: CentralCreateGrantAuthority::ParentSession {
                parent_central_session_id: parent_id.clone(),
                parent_attachment: authorized.parent_attachment.clone(),
            },
            now: time(2_000),
            expires_at: time(62_000),
        },
    );
    let registered_delegate = fixture
        .register_with_grants_on(
            &mac_b_conn,
            grant_request(
                "delegate-on-b",
                workspace(other_ws),
                HarnessKind::Claude,
                SessionKind::Delegate {
                    parent: parent_id.clone(),
                },
                ok_grant,
                RegisterMode::Initial {},
            ),
            2_100,
            grants.as_ref(),
        )
        .await
        .unwrap();
    let (delegate_id, delegate_secret) = match registered_delegate {
        SessionCallOutcome::Answered(RegisterFleetSessionReply::Registered {
            central_session_id,
            secret,
            ..
        }) => (central_session_id, secret),
        other => panic!("expected delegate registration, got {other:?}"),
    };

    // Delegate-of-delegate is refused with ParentIsDelegate.
    let nested = fixture
        .authorize_parent_remote_create_on(
            &mac_b_conn,
            &delegate_id,
            &PresentedSessionSecret::Secret {
                secret: delegate_secret,
            },
            &mac_a,
            Some(workspace(WORKSPACE)),
            2_200,
        )
        .await
        .unwrap();
    assert_eq!(
        nested,
        Err(RemoteCreateAuthorizationRefusal::ParentIsDelegate)
    );

    // Lane 3 old-host fencing: mint a second grant pinned to Parent's attachment, then simulate
    // Parent moving/reattaching to a different agent_session_id (or machine/enrollment) before
    // Target Mac B calls RegisterFleetSession -> MUST be fenced with SessionEnded!
    let fenced_grant = SessionCreateGrant::from_bytes(&[0x62; 32]);
    let _g2 = grants.register(
        &fenced_grant,
        PendingCreateGrantBinding {
            organization_id: fixture.organization_id().clone(),
            target_machine_id: mac_b.clone(),
            target_enrollment_id: enr_b.clone(),
            workspace_id: workspace(WORKSPACE),
            agent_program: HarnessKind::Claude,
            authority: CentralCreateGrantAuthority::ParentSession {
                parent_central_session_id: parent_id.clone(),
                parent_attachment: authorized.parent_attachment.clone(),
            },
            now: time(2_500),
            expires_at: time(62_500),
        },
    );
    fixture
        .execute(
            "UPDATE actor_machine_sessions SET current_agent_session_id = ?, attachment_generation = attachment_generation + 1 WHERE central_session_id = ?",
            &["parent-reattached-elsewhere", parent_id.as_str()],
        )
        .await;
    let fenced = fixture
        .register_with_grants_on(
            &mac_b_conn,
            grant_request(
                "delegate-fenced",
                workspace(WORKSPACE),
                HarnessKind::Claude,
                SessionKind::Delegate {
                    parent: parent_id.clone(),
                },
                fenced_grant,
                RegisterMode::Initial {},
            ),
            2_600,
            grants.as_ref(),
        )
        .await
        .unwrap();
    assert_eq!(
        fenced,
        SessionCallOutcome::Answered(RegisterFleetSessionReply::SessionEnded {})
    );
}

async fn count_rows(fixture: &SessionStoreFixture, sql: &'static str, bind: &str) -> i64 {
    use sqlx::{Connection as _, Row as _};

    let mut connection = fixture.open().await;
    let count: i64 = sqlx::query(sql)
        .bind(bind)
        .fetch_one(&mut connection)
        .await
        .unwrap()
        .get(0);
    connection.close().await.unwrap();
    count
}

async fn setup_live_parent_and_grant(
    mac_b_seed: u16,
    parent_agent_id: &str,
    grant_byte: u8,
) -> (
    SessionStoreFixture,
    fleet_machine_login::link_authority::ValidatedMachineConnection,
    workspace_ids::CentralSessionId,
    Arc<PendingRemoteCreateGrants>,
    fleet_actor_identity::PendingCreateGrantGuard,
    SessionCreateGrant,
) {
    let mut fixture = SessionStoreFixture::new().await;
    let mac_a_conn = fixture.capture_connection(1_000).await;
    let mac_b: MachineId = id(mac_b_seed).parse().unwrap();
    let enr_b = EnrollmentId::try_from(id(mac_b_seed + 1)).unwrap();
    fixture.add_machine(&mac_b, &enr_b, mac_b_seed + 2).await;
    fixture.allow(&mac_b, WORKSPACE).await;

    let (parent_id, parent_secret) = registered(
        fixture
            .apply(Operation::Register(register(parent_agent_id)), 1_000)
            .await
            .unwrap(),
    );
    let authorized = fixture
        .authorize_parent_remote_create_on(
            &mac_a_conn,
            &parent_id,
            &PresentedSessionSecret::Secret {
                secret: parent_secret,
            },
            &mac_b,
            Some(workspace(WORKSPACE)),
            1_500,
        )
        .await
        .unwrap()
        .expect("live parent authorized at generation 1");
    assert_eq!(
        authorized.parent_attachment.attachment_generation,
        fleet_identity_protocol::AttachmentGeneration::INITIAL
    );

    fixture.caller = SessionLookupScope {
        machine_id: mac_b.clone(),
        enrollment_id: enr_b.clone(),
    };
    let mac_b_conn = fixture.capture_connection(2_000).await;
    let grants = Arc::new(PendingRemoteCreateGrants::new());
    let grant = SessionCreateGrant::from_bytes(&[grant_byte; 32]);
    let guard = grants.register(
        &grant,
        PendingCreateGrantBinding {
            organization_id: fixture.organization_id().clone(),
            target_machine_id: mac_b,
            target_enrollment_id: enr_b,
            workspace_id: workspace(WORKSPACE),
            agent_program: HarnessKind::Claude,
            authority: CentralCreateGrantAuthority::ParentSession {
                parent_central_session_id: parent_id.clone(),
                parent_attachment: authorized.parent_attachment,
            },
            now: time(2_000),
            expires_at: time(62_000),
        },
    );
    (fixture, mac_b_conn, parent_id, grants, guard, grant)
}

#[tokio::test]
async fn parent_grant_fences_aba_generation_only_reattachment_mismatch() {
    let (mut fixture, mac_b_conn, parent_id, grants, _guard, grant) =
        setup_live_parent_and_grant(41, "parent-aba", 0x71).await;

    // Simulate an A->B->A reattachment returning to the identical (machine_id, enrollment_id,
    // agent_session_id) tuple while advancing ONLY attachment_generation (1 -> 2).
    fixture
        .execute(
            "UPDATE actor_machine_sessions SET attachment_generation = attachment_generation + 1 WHERE central_session_id = ?",
            &[parent_id.as_str()],
        )
        .await;

    let reply = fixture
        .register_with_grants_on(
            &mac_b_conn,
            grant_request(
                "delegate-aba-stale",
                workspace(WORKSPACE),
                HarnessKind::Claude,
                SessionKind::Delegate {
                    parent: parent_id.clone(),
                },
                grant,
                RegisterMode::Initial {},
            ),
            2_100,
            grants.as_ref(),
        )
        .await
        .unwrap();
    assert_eq!(
        reply,
        SessionCallOutcome::Answered(RegisterFleetSessionReply::SessionEnded {})
    );
    assert_eq!(
        count_rows(
            &fixture,
            "SELECT COUNT(*) FROM actor_machine_sessions WHERE current_agent_session_id = ?",
            "delegate-aba-stale",
        )
        .await,
        0,
        "stale ABA generation-mismatch grant must commit zero child session rows"
    );
    assert_eq!(
        count_rows(
            &fixture,
            "SELECT COUNT(*) FROM actor_delegates WHERE parent_session_id = ?",
            parent_id.as_str(),
        )
        .await,
        0,
        "stale ABA generation-mismatch grant must commit zero delegate rows"
    );
}

#[tokio::test]
async fn parent_grant_fences_detached_parent_with_session_ended() {
    let (mut fixture, mac_b_conn, parent_id, grants, _guard, grant) =
        setup_live_parent_and_grant(51, "parent-will-detach", 0x72).await;

    // Transition the Parent to SessionState::Detached while leaving the attachment tuple and
    // grant otherwise valid.
    fixture
        .execute(
            "UPDATE actor_machine_sessions SET session_state = 'detached', settled_cause = NULL, settled_at = NULL WHERE central_session_id = ?",
            &[parent_id.as_str()],
        )
        .await;

    let reply = fixture
        .register_with_grants_on(
            &mac_b_conn,
            grant_request(
                "delegate-while-detached",
                workspace(WORKSPACE),
                HarnessKind::Claude,
                SessionKind::Delegate {
                    parent: parent_id.clone(),
                },
                grant,
                RegisterMode::Initial {},
            ),
            2_100,
            grants.as_ref(),
        )
        .await
        .unwrap();
    assert_eq!(
        reply,
        SessionCallOutcome::Answered(RegisterFleetSessionReply::SessionEnded {})
    );
    assert_eq!(
        count_rows(
            &fixture,
            "SELECT COUNT(*) FROM actor_machine_sessions WHERE current_agent_session_id = ?",
            "delegate-while-detached",
        )
        .await,
        0,
        "detached parent grant must commit zero child session rows"
    );
    assert_eq!(
        count_rows(
            &fixture,
            "SELECT COUNT(*) FROM actor_delegates WHERE parent_session_id = ?",
            parent_id.as_str(),
        )
        .await,
        0,
        "detached parent grant must commit zero delegate rows"
    );
}
