//! SQLite-backed Central grant consumption, single-use replay rejection, cross-workspace
//! delegate confinement, and Lane 3 old-host fencing invariants.

use std::sync::Arc;

use fleet_actor_identity::{
    CentralCreateGrantAuthority, CentralCreateGrantConsumer, PendingCreateGrantBinding,
    PendingRemoteCreateGrants, RemoteCreateAuthorizationRefusal, SessionCallOutcome,
    SessionLookupScope,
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
        agent_program: agent_program.into(),
        session_kind,
        creator: SessionCreator::CentralGrant {
            grant,
            execution: fleet_identity_protocol::SessionStartExecution::new(
                "op-1".into(),
                "auto".into(),
                fleet_identity_protocol::RemoteSessionAccess::WorkspaceWrite,
            )
            .unwrap(),
        },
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
            execution: fleet_identity_protocol::SessionStartExecution::new(
                "op-1".into(),
                "auto".into(),
                fleet_identity_protocol::RemoteSessionAccess::WorkspaceWrite,
            )
            .unwrap(),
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
async fn parent_grant_enforces_old_host_fencing_and_workspace_equality() {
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
        Err(RemoteCreateAuthorizationRefusal::CrossWorkspaceDelegateDenied)
    );

    // Communication permission cannot override the parent workspace.
    fixture.collaborate(WORKSPACE, other_ws, "active").await;
    assert_eq!(
        fixture
            .authorize_parent_remote_create_on(
                &mac_a_conn,
                &parent_id,
                &PresentedSessionSecret::Secret {
                    secret: parent_secret.clone()
                },
                &mac_b,
                Some(workspace(other_ws)),
                1_550
            )
            .await
            .unwrap(),
        Err(RemoteCreateAuthorizationRefusal::CrossWorkspaceDelegateDenied)
    );
    let authorized = fixture
        .authorize_parent_remote_create_on(
            &mac_a_conn,
            &parent_id,
            &PresentedSessionSecret::Secret {
                secret: parent_secret.clone(),
            },
            &mac_b,
            Some(workspace(WORKSPACE)),
            1_600,
        )
        .await
        .unwrap()
        .expect("authorized in the parent workspace");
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

    // Register Delegate successfully on Mac B in the parent workspace.
    let ok_grant = SessionCreateGrant::from_bytes(&[0x61; 32]);
    let _g1 = grants.register(
        &ok_grant,
        PendingCreateGrantBinding {
            execution: fleet_identity_protocol::SessionStartExecution::new(
                "op-1".into(),
                "auto".into(),
                fleet_identity_protocol::RemoteSessionAccess::WorkspaceWrite,
            )
            .unwrap(),
            organization_id: fixture.organization_id().clone(),
            target_machine_id: mac_b.clone(),
            target_enrollment_id: enr_b.clone(),
            workspace_id: workspace(WORKSPACE),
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
                workspace(WORKSPACE),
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

    // Mac B creates a depth-two delegate back on Mac A.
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
    let nested = nested.expect("depth one may create a delegate");
    let organization_id = fixture.organization_id().clone();
    let binding = |machine: &MachineId, enrollment: &EnrollmentId, parent, attachment| {
        PendingCreateGrantBinding {
            execution: fleet_identity_protocol::SessionStartExecution::new(
                "op-1".into(),
                "auto".into(),
                fleet_identity_protocol::RemoteSessionAccess::WorkspaceWrite,
            )
            .unwrap(),
            organization_id: organization_id.clone(),
            target_machine_id: machine.clone(),
            target_enrollment_id: enrollment.clone(),
            workspace_id: workspace(WORKSPACE),
            agent_program: HarnessKind::Claude,
            authority: CentralCreateGrantAuthority::ParentSession {
                parent_central_session_id: parent,
                parent_attachment: attachment,
            },
            now: time(2_200),
            expires_at: time(62_000),
        }
    };
    let grant = SessionCreateGrant::from_bytes(&[0x71; 32]);
    let _nested_guard = grants.register(
        &grant,
        binding(
            &mac_a,
            &enr_a,
            delegate_id.clone(),
            nested.parent_attachment,
        ),
    );
    let reply = fixture
        .register_with_grants_on(
            &mac_a_conn,
            grant_request(
                "grandchild-on-a",
                workspace(WORKSPACE),
                HarnessKind::Claude,
                SessionKind::Delegate {
                    parent: delegate_id,
                },
                grant,
                RegisterMode::Initial {},
            ),
            2_300,
            grants.as_ref(),
        )
        .await
        .unwrap();
    let SessionCallOutcome::Answered(RegisterFleetSessionReply::Registered {
        central_session_id: grandchild,
        secret,
        ..
    }) = reply
    else {
        panic!("expected grandchild registration, got {reply:?}")
    };
    assert_eq!(
        fixture
            .authorize_parent_remote_create_on(
                &mac_a_conn,
                &grandchild,
                &PresentedSessionSecret::Secret { secret },
                &mac_b,
                Some(workspace(WORKSPACE)),
                2_400
            )
            .await
            .unwrap(),
        Err(RemoteCreateAuthorizationRefusal::CreatorNotAllowed)
    );

    // A correctly fenced grant still has to pass the target's own depth check.
    let invalid = SessionCreateGrant::from_bytes(&[0x72; 32]);
    let _invalid_guard = grants.register(
        &invalid,
        binding(
            &mac_b,
            &enr_b,
            grandchild.clone(),
            fleet_actor_identity::ParentAttachmentFence {
                machine_id: mac_a.clone(),
                enrollment_id: enr_a.clone(),
                agent_session_id: "grandchild-on-a".parse().unwrap(),
                attachment_generation: fleet_identity_protocol::AttachmentGeneration::INITIAL,
            },
        ),
    );
    assert!(matches!(
        fixture
            .register_with_grants_on(
                &mac_b_conn,
                grant_request(
                    "too-deep",
                    workspace(WORKSPACE),
                    HarnessKind::Claude,
                    SessionKind::Delegate { parent: grandchild },
                    invalid,
                    RegisterMode::Initial {}
                ),
                2_500,
                grants.as_ref()
            )
            .await
            .unwrap(),
        SessionCallOutcome::Answered(RegisterFleetSessionReply::Refused {
            reason: RegisterSessionRefusal::CreatorNotAllowed {}
        })
    ));

    // Lane 3 old-host fencing: mint a second grant pinned to Parent's attachment, then simulate
    // Parent moving/reattaching to a different agent_session_id (or machine/enrollment) before
    // Target Mac B calls RegisterFleetSession -> MUST be fenced with SessionEnded!
    let fenced_grant = SessionCreateGrant::from_bytes(&[0x62; 32]);
    let _g2 = grants.register(
        &fenced_grant,
        PendingCreateGrantBinding {
            execution: fleet_identity_protocol::SessionStartExecution::new(
                "op-1".into(),
                "auto".into(),
                fleet_identity_protocol::RemoteSessionAccess::WorkspaceWrite,
            )
            .unwrap(),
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
            execution: fleet_identity_protocol::SessionStartExecution::new(
                "op-1".into(),
                "auto".into(),
                fleet_identity_protocol::RemoteSessionAccess::WorkspaceWrite,
            )
            .unwrap(),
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

#[test]
fn hegel_d136_refusals_leave_the_issued_parent_grant_usable_until_commit() {
    use fleet_identity_protocol::RemoteSessionAccess;
    use hegel::generators as gs;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reached = [false; 8];
    hegel::Hegel::new(|case: hegel::TestCase| {
        let change = case.draw(gs::integers::<u8>().max_value(7));
        let other = case.draw(gs::integers::<u16>().min_value(900).max_value(999));
        runtime.block_on(async {
            let (mut fixture, connection, parent, grants, guard, grant) =
                setup_live_parent_and_grant(31, "parent", 0x45).await;
            let valid = grant_request(
                "child",
                workspace(WORKSPACE),
                HarnessKind::Claude,
                SessionKind::Delegate { parent },
                grant,
                RegisterMode::Initial {},
            );
            let pending = || {
                let SessionCreator::CentralGrant { grant, .. } = &valid.creator else {
                    panic!("fixture requires a Central grant")
                };
                grants
                    .observe_grant(
                        grant,
                        connection.organization_id(),
                        connection.machine_id(),
                        connection.enrollment_id(),
                        time(3_001),
                    )
                    .is_some()
            };
            let mut altered = valid.clone();
            let SessionCreator::CentralGrant { execution, .. } = &mut altered.creator else {
                panic!("fixture requires a Central grant")
            };
            let expected = match change {
                0 => {
                    altered.session_kind = SessionKind::Ordinary {};
                    RegisterSessionRefusal::CreatorNotAllowed {}
                }
                1 => {
                    fixture.add_workspace(other, "active").await;
                    fixture.allow(connection.machine_id(), other).await;
                    altered.workspace_id = Some(workspace(other));
                    RegisterSessionRefusal::CrossWorkspaceDelegateDenied {}
                }
                2 => {
                    altered.session_kind = SessionKind::Delegate {
                        parent: id(other).parse().unwrap(),
                    };
                    RegisterSessionRefusal::ParentNotValid {}
                }
                3 => {
                    altered.mode = RegisterMode::CrashRecovery {};
                    RegisterSessionRefusal::CreatorNotAllowed {}
                }
                4 => {
                    execution.operation_id = id(other).try_into().unwrap();
                    RegisterSessionRefusal::CreatorNotAllowed {}
                }
                5 => {
                    execution.mode = "plan".to_owned().try_into().unwrap();
                    RegisterSessionRefusal::CreatorNotAllowed {}
                }
                6 => {
                    execution.access = RemoteSessionAccess::WriteRestricted;
                    RegisterSessionRefusal::CreatorNotAllowed {}
                }
                7 => {
                    fixture
                        .execute("UPDATE workspace_members SET role='workspace_member'", &[])
                        .await;
                    RegisterSessionRefusal::MachineOwnerNotMember {}
                }
                _ => panic!("case exceeds generator bounds"),
            };
            let result = fixture
                .register_with_grants_on(&connection, altered, 3_000, grants.as_ref())
                .await
                .unwrap();
            assert_eq!(
                result,
                SessionCallOutcome::Answered(RegisterFleetSessionReply::Refused {
                    reason: expected
                })
            );
            assert!(pending());
            assert_eq!(
                fixture
                    .count("SELECT COUNT(*) FROM actor_machine_sessions")
                    .await,
                1
            );
            if change == 7 {
                fixture
                    .execute("UPDATE workspace_members SET role='workspace_manager'", &[])
                    .await;
            }
            let result = fixture
                .register_with_grants_on(&connection, valid.clone(), 3_001, grants.as_ref())
                .await
                .unwrap();
            let SessionCallOutcome::Answered(RegisterFleetSessionReply::Registered {
                central_session_id,
                address,
                ..
            }) = result
            else {
                panic!("valid retry did not commit")
            };
            assert!(!pending());
            assert!(guard.verify_settled(
                &central_session_id,
                connection.machine_id(),
                &address.session_id
            ));
            reached[usize::from(change)] = true;
        });
    })
    .settings(hegel::Settings::new().test_cases(48))
    .run();
    assert_eq!(reached, [true; 8]);
}
