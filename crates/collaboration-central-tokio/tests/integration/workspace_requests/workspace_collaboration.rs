//! Dual-host V1 parity (Tokio): bilateral collaboration lifecycle, full governance parity
//! (proposer & accepter revocation, outsider refusal on accept & revoke, non-person refusal),
//! idempotent replay & `RequestIdReused` across all 5 mutating ops, and store reopen persistence.
use super::support::*;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_tokio::TokioWorkspaceHost;
use fleet_identity_protocol::OrganizationId;
use workspace_ids::{MachineId, PersonId, ThreadId, WorkspaceId};
use workspace_model as m;
use workspace_model::workspace_collaboration_wire::{
    CollaborationCaller, CollaborationPageLimit, WorkspaceCollaborationAnswer,
    WorkspaceCollaborationCommand, WorkspaceCollaborationOperation, WorkspaceCollaborationRefusal,
    WorkspaceCollaborationResult, WorkspaceCollaborationState,
};

pub(super) fn person_caller(person: &str) -> CollaborationCaller {
    CollaborationCaller::Person {
        person_id: person.parse::<PersonId>().unwrap(),
    }
}

pub(super) async fn create_named_workspace(
    host: &TokioWorkspaceHost,
    caller: &collaboration_central_core::WorkspaceCaller,
    request_num: u32,
    label: &str,
) -> WorkspaceId {
    let reply = call(
        host,
        caller,
        None,
        request_num,
        m::WorkspaceOperation::CreateWorkspace { name: name(label) },
    )
    .await;
    match reply.result {
        m::WorkspaceResult::Done(m::WorkspaceAnswer::WorkspaceCreated { workspace }) => {
            workspace.workspace_id
        }
        other => panic!("create workspace failed: {other:?}"),
    }
}

pub(super) struct SessionSeed<'a> {
    pub organization: &'a OrganizationId,
    pub machine_id: &'a MachineId,
    pub enrollment_id: &'a str,
    pub session_id: &'a str,
    pub workspace_id: &'a WorkspaceId,
    pub allowance_id_num: u32,
    pub central_session_num: u32,
    pub now: i64,
}

pub(super) async fn seed_allowance_and_session(host: &TokioWorkspaceHost, seed: SessionSeed<'_>) {
    let runtime = host.central(seed.organization).await.unwrap();
    let at = chrono::DateTime::from_timestamp(seed.now, 0)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let central_session_id = id::<workspace_ids::CentralSessionId>(seed.central_session_num);
    let _enrollment: fleet_identity_protocol::EnrollmentId =
        seed.enrollment_id.to_owned().try_into().unwrap();
    let _session: workspace_ids::SessionId = seed.session_id.parse().unwrap();
    let allowance_id = id::<WorkspaceId>(seed.allowance_id_num);
    let change_req_id = id::<WorkspaceId>(seed.allowance_id_num + 1);
    let statements = vec![
        GuardedStatement {
            statement: Statement {
                sql: "INSERT INTO login_machine_allowances (allowance_id, machine_id, workspace_id, state, change_request_id, change_origin, created_at, updated_at) VALUES (?, ?, ?, 'active', ?, 'person', ?, ?)",
                args: vec![
                    text(&allowance_id),
                    text(seed.machine_id),
                    text(seed.workspace_id),
                    text(&change_req_id),
                    text(&at),
                    text(&at),
                ],
            },
            expect: RowExpectation::Exactly(1),
        },
        GuardedStatement {
            statement: Statement {
                sql: "INSERT INTO actor_identities (actor_id, actor_kind, notice_cadence, created_at, updated_at) VALUES (?, 'session', 'm15', ?, ?)",
                args: vec![text(&central_session_id), text(&at), text(&at)],
            },
            expect: RowExpectation::Exactly(1),
        },
        GuardedStatement {
            statement: Statement {
                sql: "INSERT INTO actor_machine_sessions (central_session_id, launch_machine_id, launch_enrollment_id, launch_agent_session_id, current_machine_id, current_enrollment_id, current_agent_session_id, attachment_generation, workspace_id, agent_program, session_kind, creator_kind, creator_actor_id, secret_hash, secret_binding_state, session_state, registered_at, settled_cause, settled_at, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?2, ?3, ?4, 1, ?5, 'codex', 'ordinary', 'operator', NULL, 'QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkI', 'confirmed', 'active', ?6, NULL, NULL, ?7, ?8)",
                args: vec![
                    text(&central_session_id),
                    text(seed.machine_id),
                    text(seed.enrollment_id),
                    text(seed.session_id),
                    text(seed.workspace_id),
                    text(&at),
                    text(&at),
                    text(&at),
                ],
            },
            expect: RowExpectation::Exactly(1),
        },
    ];
    assert!(matches!(
        runtime
            .runtime()
            .statement_host()
            .run_batch(StatementBatch {
                statements,
                alarm: AlarmUpdate::Unchanged,
            })
            .await
            .unwrap(),
        BatchOutcome::Applied { .. }
    ));
}

pub(super) async fn set_allowance_state(
    host: &TokioWorkspaceHost,
    organization: &OrganizationId,
    machine_id: &MachineId,
    workspace_id: &WorkspaceId,
    state: &str,
    now: i64,
) {
    let runtime = host.central(organization).await.unwrap();
    let at = chrono::DateTime::from_timestamp(now, 0)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let batch = StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement {
                sql: "UPDATE login_machine_allowances SET state = ?, updated_at = ? WHERE machine_id = ? AND workspace_id = ?",
                args: vec![text(state), text(&at), text(machine_id), text(workspace_id)],
            },
            expect: RowExpectation::Exactly(1),
        }],
        alarm: AlarmUpdate::Unchanged,
    };
    assert!(matches!(
        runtime
            .runtime()
            .statement_host()
            .run_batch(batch)
            .await
            .unwrap(),
        BatchOutcome::Applied { .. }
    ));
}

pub(super) async fn resolve_session_actor_id(
    host: &TokioWorkspaceHost,
    organization: &OrganizationId,
    session_name: &str,
) -> m::ActorIdentityId {
    let runtime = host.central(organization).await.unwrap();
    let actors = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: collaboration_central_conformance::canonical_actor_readback!(
                "SELECT actor_identity_id, identity FROM canonical_actors"
            ),
            args: vec![],
        })
        .await
        .unwrap();
    actors
        .rows
        .iter()
        .find_map(|row| match (&row[0], &row[1]) {
            (SqlValue::Text(actor_id), SqlValue::Text(identity))
                if identity.contains(session_name) =>
            {
                Some(actor_id.parse().unwrap())
            }
            _ => None,
        })
        .expect("session must have a canonical actor")
}

#[tokio::test]
async fn bilateral_lifecycle_governance_idempotency_non_person_and_reopen() {
    let fixture = Fixture::new().await;
    let org = fixture.caller.organization_id().clone();
    let runtime = fixture.host.central(&org).await.unwrap();

    let ws_a = fixture.workspace.clone();
    let ws_b = create_named_workspace(&fixture.host, &fixture.caller, 3001, "Peer Beta").await;
    let ws_c = create_named_workspace(&fixture.host, &fixture.caller, 3002, "Outsider Gamma").await;
    let missing_ws: WorkspaceId = id(3999);
    let owner = person_caller(signed::OWNER);

    // 1. Non-person caller is refused with PersonCallerRequired.
    assert_eq!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: CollaborationCaller::Session {
                    session: session(&fixture.caller),
                },
                operation: WorkspaceCollaborationOperation::Propose {
                    request_id: id(3100),
                    proposing_workspace_id: ws_a.clone(),
                    peer_workspace_id: ws_b.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::PersonCallerRequired {},
        }
    );

    // 2. Same workspace & missing workspace refused.
    assert_eq!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Propose {
                    request_id: id(3101),
                    proposing_workspace_id: ws_a.clone(),
                    peer_workspace_id: ws_a.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::SameWorkspaceNotAllowed {
                workspace_id: ws_a.clone(),
            },
        }
    );
    assert_eq!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Propose {
                    request_id: id(3102),
                    proposing_workspace_id: ws_a.clone(),
                    peer_workspace_id: missing_ws.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::WorkspaceNotFound {
                workspace_id: missing_ws,
            },
        }
    );

    // 3. Propose ws_b -> ws_a (reversed order verifies canonical pair) + idempotent replay + RequestIdReused.
    let propose_op = WorkspaceCollaborationOperation::Propose {
        request_id: id(3103),
        proposing_workspace_id: ws_b.clone(),
        peer_workspace_id: ws_a.clone(),
    };
    let proposed = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: propose_op.clone(),
        })
        .await
        .unwrap();
    let collab = match &proposed {
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Proposed { collaboration, .. },
        } => collaboration.clone(),
        other => panic!("expected Proposed, got {other:?}"),
    };
    assert_eq!(collab.state(), WorkspaceCollaborationState::Proposed);
    assert!(collab.workspace_a_id() < collab.workspace_b_id());
    assert_eq!(collab.proposed_by_workspace_id(), &ws_b);
    assert_eq!(collab.proposed_by_person_id().as_str(), signed::OWNER);

    assert_eq!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: propose_op,
            })
            .await
            .unwrap(),
        proposed
    );
    assert_eq!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Propose {
                    request_id: id(3103),
                    proposing_workspace_id: ws_a.clone(),
                    peer_workspace_id: ws_c.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::RequestIdReused {},
        }
    );

    // 4. Proposer self-approval and third-workspace Accept & Revoke are refused.
    assert_eq!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Accept {
                    request_id: id(3104),
                    collaboration_id: collab.collaboration_id().clone(),
                    accepting_workspace_id: ws_b.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::ProposerCannotSelfApprove {
                proposing_workspace_id: ws_b.clone(),
            },
        }
    );
    assert_eq!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Accept {
                    request_id: id(3105),
                    collaboration_id: collab.collaboration_id().clone(),
                    accepting_workspace_id: ws_c.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::WorkspaceNotInPair {
                workspace_id: ws_c.clone(),
            },
        }
    );
    assert_eq!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Revoke {
                    request_id: id(3120),
                    collaboration_id: collab.collaboration_id().clone(),
                    revoking_workspace_id: ws_c.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::WorkspaceNotInPair {
                workspace_id: ws_c.clone(),
            },
        }
    );

    // 5. Premature thread invite while Proposed refused.
    let area_a = fixture.area(3106).await;
    let thread_a = fixture.thread(3107, area_a.clone()).await;
    let thread_a2 = fixture.thread(3121, area_a).await;
    assert!(matches!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::InviteWorkspaceToThread {
                    request_id: id(3108),
                    host_workspace_id: ws_a.clone(),
                    thread_id: thread_a.clone(),
                    invited_workspace_id: ws_b.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::CollaborationNotActive {
                state: Some(WorkspaceCollaborationState::Proposed),
                ..
            },
        }
    ));

    // 6. Peer ws_a accepts -> Active + Accept idempotent replay & RequestIdReused.
    let accept_op = WorkspaceCollaborationOperation::Accept {
        request_id: id(3109),
        collaboration_id: collab.collaboration_id().clone(),
        accepting_workspace_id: ws_a.clone(),
    };
    let accepted = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: accept_op.clone(),
        })
        .await
        .unwrap();
    let active = match &accepted {
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Accepted { collaboration, .. },
        } => collaboration.clone(),
        other => panic!("expected Accepted, got {other:?}"),
    };
    assert_eq!(active.state(), WorkspaceCollaborationState::Active);
    assert_eq!(active.accepted_by_workspace_id(), Some(&ws_a));
    assert_eq!(
        active.accepted_by_person_id().map(|p| p.as_str()),
        Some(signed::OWNER)
    );
    assert!(active.accepted_at().is_some());
    assert_eq!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: accept_op,
            })
            .await
            .unwrap(),
        accepted
    );
    assert_eq!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Accept {
                    request_id: id(3109),
                    collaboration_id: collab.collaboration_id().clone(),
                    accepting_workspace_id: ws_b.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::RequestIdReused {},
        }
    );

    // 7. Missing thread refused; InviteWorkspaceToThread + idempotent replay + RequestIdReused;
    //    RevokeSharedThreadInvitation + idempotent replay + RequestIdReused.
    let missing_thread: ThreadId = id(3998);
    assert_eq!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::InviteWorkspaceToThread {
                    request_id: id(3110),
                    host_workspace_id: ws_a.clone(),
                    thread_id: missing_thread.clone(),
                    invited_workspace_id: ws_b.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::ThreadNotInHostWorkspace {
                host_workspace_id: ws_a.clone(),
                thread_id: missing_thread,
            },
        }
    );
    let invite_op = WorkspaceCollaborationOperation::InviteWorkspaceToThread {
        request_id: id(3111),
        host_workspace_id: ws_a.clone(),
        thread_id: thread_a.clone(),
        invited_workspace_id: ws_b.clone(),
    };
    let invited = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: invite_op.clone(),
        })
        .await
        .unwrap();
    assert!(matches!(
        invited,
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::SharedThreadInvited { .. }
        }
    ));
    assert_eq!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: invite_op,
            })
            .await
            .unwrap(),
        invited
    );
    assert_eq!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::InviteWorkspaceToThread {
                    request_id: id(3111),
                    host_workspace_id: ws_a.clone(),
                    thread_id: thread_a2.clone(),
                    invited_workspace_id: ws_b.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::RequestIdReused {},
        }
    );

    // Invite thread_a2 then revoke its invitation and verify replay + RequestIdReused.
    assert!(matches!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::InviteWorkspaceToThread {
                    request_id: id(3122),
                    host_workspace_id: ws_a.clone(),
                    thread_id: thread_a2.clone(),
                    invited_workspace_id: ws_b.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::SharedThreadInvited { .. }
        }
    ));
    let revoke_thread_op = WorkspaceCollaborationOperation::RevokeSharedThreadInvitation {
        request_id: id(3123),
        host_workspace_id: ws_a.clone(),
        thread_id: thread_a2.clone(),
        invited_workspace_id: ws_b.clone(),
    };
    let thread_revoked = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: revoke_thread_op.clone(),
        })
        .await
        .unwrap();
    assert!(matches!(
        thread_revoked,
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::SharedThreadInvitationRevoked { .. }
        }
    ));
    assert_eq!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: revoke_thread_op,
            })
            .await
            .unwrap(),
        thread_revoked
    );
    assert_eq!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::RevokeSharedThreadInvitation {
                    request_id: id(3123),
                    host_workspace_id: ws_a.clone(),
                    thread_id: thread_a.clone(),
                    invited_workspace_id: ws_b.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::RequestIdReused {},
        }
    );

    // 8. Close and reopen owning SQLite host: collaboration & surviving shared thread persist.
    let root_path = fixture.root.path().to_path_buf();
    let clock = fixture.clock.clone();
    let jwks_url = fixture.keys.url.clone();
    fixture.host.close().await;
    let reopened = TokioWorkspaceHost::open_with_signin(&root_path, clock, settings(&jwks_url))
        .await
        .unwrap();
    let reopened_runtime = reopened.central(&org).await.unwrap();

    match reopened_runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::List {
                workspace_id: ws_a.clone(),
                state: Some(WorkspaceCollaborationState::Active),
                limit: CollaborationPageLimit::default(),
                after_collaboration_id: None,
            },
        })
        .await
        .unwrap()
    {
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Listed { collaborations, .. },
        } => {
            assert_eq!(collaborations.len(), 1);
            assert_eq!(
                collaborations[0].collaboration_id(),
                collab.collaboration_id()
            );
            assert_eq!(
                collaborations[0].state(),
                WorkspaceCollaborationState::Active
            );
        }
        other => panic!("expected Listed after reopen, got {other:?}"),
    }
    match reopened_runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::ListSharedThreads {
                workspace_id: ws_b.clone(),
                peer_workspace_id: Some(ws_a.clone()),
                limit: CollaborationPageLimit::default(),
                after: None,
            },
        })
        .await
        .unwrap()
    {
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::SharedThreadsListed { invitations, .. },
        } => {
            assert_eq!(invitations.len(), 1);
            assert_eq!(invitations[0].thread_id(), &thread_a);
        }
        other => panic!("expected SharedThreadsListed after reopen, got {other:?}"),
    }

    // 9. Third-workspace Revoke on Active collaboration is refused; ACCEPTING workspace (ws_a)
    //    revokes -> terminal Revoked + Revoke idempotent replay & RequestIdReused.
    assert_eq!(
        reopened_runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Revoke {
                    request_id: id(3124),
                    collaboration_id: collab.collaboration_id().clone(),
                    revoking_workspace_id: ws_c.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::WorkspaceNotInPair {
                workspace_id: ws_c.clone(),
            },
        }
    );
    let revoke_op = WorkspaceCollaborationOperation::Revoke {
        request_id: id(3112),
        collaboration_id: collab.collaboration_id().clone(),
        revoking_workspace_id: ws_a.clone(),
    };
    let revoked = reopened_runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: revoke_op.clone(),
        })
        .await
        .unwrap();
    match &revoked {
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Revoked { collaboration, .. },
        } => {
            assert_eq!(collaboration.state(), WorkspaceCollaborationState::Revoked);
            assert_eq!(collaboration.revoked_by_workspace_id(), Some(&ws_a));
            assert_eq!(
                collaboration.revoked_by_person_id().map(|p| p.as_str()),
                Some(signed::OWNER)
            );
            assert!(collaboration.revoked_at().is_some());
        }
        other => panic!("expected Revoked by accepting workspace, got {other:?}"),
    }
    assert_eq!(
        reopened_runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: revoke_op,
            })
            .await
            .unwrap(),
        revoked
    );
    assert_eq!(
        reopened_runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Revoke {
                    request_id: id(3112),
                    collaboration_id: collab.collaboration_id().clone(),
                    revoking_workspace_id: ws_b.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::RequestIdReused {},
        }
    );

    // 10. Also prove PROPOSING workspace can revoke an Active pair (ws_a proposes ws_c, ws_c accepts, ws_a revokes).
    let collab_ac_id = match reopened_runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Propose {
                request_id: id(3125),
                proposing_workspace_id: ws_a.clone(),
                peer_workspace_id: ws_c.clone(),
            },
        })
        .await
        .unwrap()
    {
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Proposed { collaboration, .. },
        } => collaboration.collaboration_id().clone(),
        other => panic!("expected Proposed for ws_a <-> ws_c, got {other:?}"),
    };
    assert!(matches!(
        reopened_runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Accept {
                    request_id: id(3126),
                    collaboration_id: collab_ac_id.clone(),
                    accepting_workspace_id: ws_c.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Accepted { .. }
        }
    ));
    assert!(matches!(
        reopened_runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Revoke {
                    request_id: id(3127),
                    collaboration_id: collab_ac_id,
                    revoking_workspace_id: ws_a.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Revoked { collaboration, .. }
        } if collaboration.state() == WorkspaceCollaborationState::Revoked
            && collaboration.revoked_by_workspace_id() == Some(&ws_a)
    ));

    // 11. Accept after Revoked is refused; shared threads drop to zero immediately.
    assert_eq!(
        reopened_runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Accept {
                    request_id: id(3113),
                    collaboration_id: collab.collaboration_id().clone(),
                    accepting_workspace_id: ws_a.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::CollaborationAlreadyRevoked {
                collaboration_id: collab.collaboration_id().clone(),
            },
        }
    );
    match reopened_runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner,
            operation: WorkspaceCollaborationOperation::ListSharedThreads {
                workspace_id: ws_b,
                peer_workspace_id: Some(ws_a),
                limit: CollaborationPageLimit::default(),
                after: None,
            },
        })
        .await
        .unwrap()
    {
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::SharedThreadsListed { invitations, .. },
        } => assert!(invitations.is_empty()),
        other => panic!("expected empty SharedThreadsListed after revoke, got {other:?}"),
    }

    reopened.close().await;
}
