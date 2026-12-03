//! Dual-host V1 parity (Tokio): bilateral collaboration lifecycle, governance,
//! non-person caller refusal, idempotency, reopen persistence, O(1) shared-thread
//! discovery (100 / 1,000 / 10,000 unshared threads + EXPLAIN QUERY PLAN), and privacy.
use super::support::*;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_core::LIST_SHARED_THREADS_BY_INVITED_SQL;
use collaboration_central_tokio::TokioWorkspaceHost;
use fleet_identity_protocol::OrganizationId;
use router_clock::RuntimeClock;
use std::time::Duration;
use workspace_ids::{MachineId, PersonId, SessionRef, ThreadId, WorkspaceId};
use workspace_model as m;
use workspace_model::workspace_collaboration_wire::{
    CollaborationCaller, CollaborationPageLimit, WorkspaceCollaborationAnswer,
    WorkspaceCollaborationCommand, WorkspaceCollaborationOperation, WorkspaceCollaborationRefusal,
    WorkspaceCollaborationResult, WorkspaceCollaborationState,
};

fn person_caller(person: &str) -> CollaborationCaller {
    CollaborationCaller::Person {
        person_id: person.parse::<PersonId>().unwrap(),
    }
}

async fn create_named_workspace(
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
    let central_session_id = id::<WorkspaceId>(seed.central_session_num);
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
                sql: "INSERT INTO actor_identities (actor_id, actor_kind, notice_cadence, created_at, updated_at) VALUES (?, 'agent_session', 'm15', ?, ?)",
                args: vec![text(&central_session_id), text(&at), text(&at)],
            },
            expect: RowExpectation::Exactly(1),
        },
        GuardedStatement {
            statement: Statement {
                sql: "INSERT INTO actor_machine_sessions (central_session_id, machine_id, enrollment_id, agent_session_id, workspace_id, agent_program, session_kind, creator_kind, creator_actor_id, secret_hash, secret_binding_state, session_state, registered_at, settled_cause, settled_at, created_at, updated_at) VALUES (?, ?, ?, ?, ?, 'codex', 'primary', 'person', NULL, 'hash-test', 'bound', 'active', ?, NULL, NULL, ?, ?)",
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
            sql: "SELECT actor_identity_id, identity FROM access_actor_identities",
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
        .expect("session actor must exist in access_actor_identities")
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
    let session_refusal = runtime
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
        .unwrap();
    assert_eq!(
        session_refusal,
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::PersonCallerRequired {},
        }
    );

    // 2. Same workspace refused.
    let same_ws = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Propose {
                request_id: id(3101),
                proposing_workspace_id: ws_a.clone(),
                peer_workspace_id: ws_a.clone(),
            },
        })
        .await
        .unwrap();
    assert_eq!(
        same_ws,
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::SameWorkspaceNotAllowed {
                workspace_id: ws_a.clone(),
            },
        }
    );

    // 3. Nonexistent workspace refused.
    let missing = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Propose {
                request_id: id(3102),
                proposing_workspace_id: ws_a.clone(),
                peer_workspace_id: missing_ws.clone(),
            },
        })
        .await
        .unwrap();
    assert_eq!(
        missing,
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::WorkspaceNotFound {
                workspace_id: missing_ws,
            },
        }
    );

    // 4. Propose ws_b -> ws_a (deliberately reversed order to verify canonical pair sorting).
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

    // 5. Idempotent replay returns exact cached answer; reused request_id with different body refuses.
    let replay = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: propose_op,
        })
        .await
        .unwrap();
    assert_eq!(replay, proposed);
    let reused = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Propose {
                request_id: id(3103),
                proposing_workspace_id: ws_a.clone(),
                peer_workspace_id: ws_c.clone(),
            },
        })
        .await
        .unwrap();
    assert_eq!(
        reused,
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::RequestIdReused {},
        }
    );

    // 6. Proposer self-approval and third-workspace accept/revoke are refused.
    let self_accept = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Accept {
                request_id: id(3104),
                collaboration_id: collab.collaboration_id().clone(),
                accepting_workspace_id: ws_b.clone(),
            },
        })
        .await
        .unwrap();
    assert_eq!(
        self_accept,
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::ProposerCannotSelfApprove {
                proposing_workspace_id: ws_b.clone(),
            },
        }
    );
    let outsider = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Accept {
                request_id: id(3105),
                collaboration_id: collab.collaboration_id().clone(),
                accepting_workspace_id: ws_c.clone(),
            },
        })
        .await
        .unwrap();
    assert_eq!(
        outsider,
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::WorkspaceNotInPair {
                workspace_id: ws_c.clone(),
            },
        }
    );

    // 7. Inviting a thread while Proposed (not yet Active) is refused.
    let area_a = fixture.area(3106).await;
    let thread_a = fixture.thread(3107, area_a).await;
    let premature_invite = runtime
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
        .unwrap();
    assert!(matches!(
        premature_invite,
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::CollaborationNotActive {
                state: Some(WorkspaceCollaborationState::Proposed),
                ..
            },
        }
    ));

    // 8. Peer ws_a accepts -> Active.
    let accepted = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Accept {
                request_id: id(3109),
                collaboration_id: collab.collaboration_id().clone(),
                accepting_workspace_id: ws_a.clone(),
            },
        })
        .await
        .unwrap();
    let active = match accepted {
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Accepted { collaboration, .. },
        } => collaboration,
        other => panic!("expected Accepted, got {other:?}"),
    };
    assert_eq!(active.state(), WorkspaceCollaborationState::Active);
    assert_eq!(
        active.accepted_by_person_id().map(|p| p.as_str()),
        Some(signed::OWNER)
    );
    assert!(active.accepted_at().is_some());

    // 9. Nonexistent thread in host workspace is refused; valid thread invite succeeds.
    let missing_thread: ThreadId = id(3998);
    let bad_thread = runtime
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
        .unwrap();
    assert_eq!(
        bad_thread,
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::ThreadNotInHostWorkspace {
                host_workspace_id: ws_a.clone(),
                thread_id: missing_thread,
            },
        }
    );
    let invited = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::InviteWorkspaceToThread {
                request_id: id(3111),
                host_workspace_id: ws_a.clone(),
                thread_id: thread_a.clone(),
                invited_workspace_id: ws_b.clone(),
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        invited,
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::SharedThreadInvited { .. }
        }
    ));

    // 10. Close and reopen owning SQLite host: both collaboration and shared-thread invitation persist.
    let root_path = fixture.root.path().to_path_buf();
    let clock = fixture.clock.clone();
    let jwks_url = fixture.keys.url.clone();
    fixture.host.close().await;
    let reopened = TokioWorkspaceHost::open_with_signin(&root_path, clock, settings(&jwks_url))
        .await
        .unwrap();
    let reopened_runtime = reopened.central(&org).await.unwrap();

    let listed = reopened_runtime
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
        .unwrap();
    match listed {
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
    let shared_after_reopen = reopened_runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::ListSharedThreads {
                workspace_id: ws_b.clone(),
                peer_workspace_id: Some(ws_a.clone()),
                limit: CollaborationPageLimit::default(),
                after_thread_id: None,
            },
        })
        .await
        .unwrap();
    match shared_after_reopen {
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::SharedThreadsListed { invitations, .. },
        } => {
            assert_eq!(invitations.len(), 1);
            assert_eq!(invitations[0].thread_id(), &thread_a);
        }
        other => panic!("expected SharedThreadsListed after reopen, got {other:?}"),
    }

    // 11. Either side revokes -> terminal Revoked; subsequent accept is refused with CollaborationAlreadyRevoked.
    let revoked = reopened_runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Revoke {
                request_id: id(3112),
                collaboration_id: collab.collaboration_id().clone(),
                revoking_workspace_id: ws_b.clone(),
            },
        })
        .await
        .unwrap();
    match revoked {
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Revoked { collaboration, .. },
        } => {
            assert_eq!(collaboration.state(), WorkspaceCollaborationState::Revoked);
            assert_eq!(collaboration.revoked_by_workspace_id(), Some(&ws_b));
            assert_eq!(
                collaboration.revoked_by_person_id().map(|p| p.as_str()),
                Some(signed::OWNER)
            );
            assert!(collaboration.revoked_at().is_some());
        }
        other => panic!("expected Revoked, got {other:?}"),
    }
    let accept_after_revoke = reopened_runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Accept {
                request_id: id(3113),
                collaboration_id: collab.collaboration_id().clone(),
                accepting_workspace_id: ws_a.clone(),
            },
        })
        .await
        .unwrap();
    assert_eq!(
        accept_after_revoke,
        WorkspaceCollaborationResult::Refused {
            refusal: WorkspaceCollaborationRefusal::CollaborationAlreadyRevoked {
                collaboration_id: collab.collaboration_id().clone(),
            },
        }
    );
    // Shared threads drop to zero immediately once the bilateral collaboration is Revoked.
    let shared_after_revoke = reopened_runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner,
            operation: WorkspaceCollaborationOperation::ListSharedThreads {
                workspace_id: ws_b,
                peer_workspace_id: Some(ws_a),
                limit: CollaborationPageLimit::default(),
                after_thread_id: None,
            },
        })
        .await
        .unwrap();
    match shared_after_revoke {
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::SharedThreadsListed { invitations, .. },
        } => assert!(invitations.is_empty()),
        other => panic!("expected empty SharedThreadsListed after revoke, got {other:?}"),
    }

    reopened.close().await;
}

#[tokio::test]
async fn o1_shared_thread_discovery_across_100_1000_10000_unshared_threads_and_privacy() {
    let fixture = Fixture::new().await;
    let org = fixture.caller.organization_id().clone();
    let runtime = fixture.host.central(&org).await.unwrap();
    let owner = person_caller(signed::OWNER);

    let ws_a = fixture.workspace.clone();
    let ws_b = create_named_workspace(&fixture.host, &fixture.caller, 3201, "Invited Peer").await;

    // Establish Active bilateral collaboration ws_a <-> ws_b.
    let proposed = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Propose {
                request_id: id(3202),
                proposing_workspace_id: ws_a.clone(),
                peer_workspace_id: ws_b.clone(),
            },
        })
        .await
        .unwrap();
    let collab_id = match proposed {
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Proposed { collaboration, .. },
        } => collaboration.collaboration_id().clone(),
        other => panic!("expected Proposed, got {other:?}"),
    };
    let accepted = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Accept {
                request_id: id(3203),
                collaboration_id: collab_id,
                accepting_workspace_id: ws_b.clone(),
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        accepted,
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Accepted { .. }
        }
    ));

    let area_a = fixture.area(3204).await;
    let invited_t1 = fixture.thread(3205, area_a.clone()).await;
    let invited_t2 = fixture.thread(3206, area_a.clone()).await;
    for (req, thread_id) in [(3207, invited_t1.clone()), (3208, invited_t2.clone())] {
        let res = runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::InviteWorkspaceToThread {
                    request_id: id(req),
                    host_workspace_id: ws_a.clone(),
                    thread_id,
                    invited_workspace_id: ws_b.clone(),
                },
            })
            .await
            .unwrap();
        assert!(matches!(
            res,
            WorkspaceCollaborationResult::Done {
                answer: WorkspaceCollaborationAnswer::SharedThreadInvited { .. }
            }
        ));
    }

    // Bulk-insert unshared threads in ws_a at scales 100, 1,000, and 10,000.
    let creator_actor = resolve_session_actor_id(&fixture.host, &org, "test-session").await;
    let at = fixture
        .clock
        .utc_now()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let mut inserted_so_far: i64 = 0;
    for target_total in [100_i64, 1_000_i64, 10_000_i64] {
        let start = inserted_so_far + 1;
        let count = u64::try_from(target_total - inserted_so_far).unwrap();
        fixture
            .workspace_execute(
                "WITH RECURSIVE seq(n) AS (VALUES(?1) UNION ALL SELECT n+1 FROM seq WHERE n < ?2) INSERT INTO workspace_threads (thread_id, area_id, title, creator, state, created_at, updated_at) SELECT printf('01890f2e-7b4c-7cc0-98c4-00aa%08x', n), ?3, printf('Unshared %d', n), ?4, 'open', ?5, ?5 FROM seq",
                vec![
                    SqlValue::Integer(start.try_into().unwrap()),
                    SqlValue::Integer(target_total.try_into().unwrap()),
                    text(&area_a),
                    text(&creator_actor),
                    text(&at),
                ],
                RowExpectation::Exactly(count),
            )
            .await;
        inserted_so_far = target_total;

        let listed = runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::ListSharedThreads {
                    workspace_id: ws_b.clone(),
                    peer_workspace_id: Some(ws_a.clone()),
                    limit: CollaborationPageLimit::default(),
                    after_thread_id: None,
                },
            })
            .await
            .unwrap();
        match listed {
            WorkspaceCollaborationResult::Done {
                answer: WorkspaceCollaborationAnswer::SharedThreadsListed { invitations, .. },
            } => {
                let mut found: Vec<ThreadId> = invitations
                    .into_iter()
                    .map(|v| v.thread_id().clone())
                    .collect();
                let mut expected = vec![invited_t1.clone(), invited_t2.clone()];
                found.sort();
                expected.sort();
                assert_eq!(
                    found, expected,
                    "at {target_total} unshared threads, only the 2 invited threads may appear"
                );
            }
            other => panic!("expected SharedThreadsListed at {target_total}, got {other:?}"),
        }
    }

    // Verify EXPLAIN QUERY PLAN uses workspace_shared_threads_by_invited with zero table SCAN.
    static PLAN_SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let plan_sql: &'static str = PLAN_SQL
        .get_or_init(|| format!("EXPLAIN QUERY PLAN {LIST_SHARED_THREADS_BY_INVITED_SQL}"))
        .as_str();
    let plan = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: plan_sql,
            args: vec![
                text(&ws_b),
                text(&ws_a),
                SqlValue::Null,
                SqlValue::Integer(100_i64.try_into().unwrap()),
            ],
        })
        .await
        .unwrap();
    let details: Vec<String> = plan
        .rows
        .iter()
        .filter_map(|row| match row.get(3) {
            Some(SqlValue::Text(detail)) => Some(detail.clone()),
            _ => None,
        })
        .collect();
    assert!(
        details
            .iter()
            .any(|detail| detail.contains("USING INDEX workspace_shared_threads_by_invited")),
        "expected index workspace_shared_threads_by_invited, got {details:?}"
    );
    assert!(
        details.iter().all(|detail| !detail.contains("SCAN")),
        "unexpected full table SCAN in plan: {details:?}"
    );

    // Privacy while Active: internal project role grant, internal work log, and uninvited thread
    // produce ZERO notices for a registered ws_b session.
    let machine_b: MachineId = id(3300);
    let enrollment_b = id::<WorkspaceId>(3301).to_string();
    let now_s = fixture.clock.utc_now().timestamp();
    seed_machine_for(&fixture.host, &org, &machine_b, 3301, now_s).await;
    seed_allowance_and_session(
        &fixture.host,
        SessionSeed {
            organization: &org,
            machine_id: &machine_b,
            enrollment_id: &enrollment_b,
            session_id: "peer-b-privacy",
            workspace_id: &ws_b,
            allowance_id_num: 3310,
            central_session_num: 3320,
            now: now_s,
        },
    )
    .await;
    let sess_b = SessionRef {
        machine_id: machine_b.clone(),
        session_id: "peer-b-privacy".to_owned().try_into().unwrap(),
    };
    let caller_b = authenticated(
        &fixture.host,
        m::Caller::Session(sess_b.clone()),
        &enrollment_b,
        now_s,
    )
    .await;
    // Register sess_b in access_actor_identities via a read on ws_b.
    let _ = call(
        &fixture.host,
        &caller_b,
        Some(ws_b.clone()),
        3330,
        m::WorkspaceOperation::List {
            query: m::ListQuery::Areas {
                include_archived: false,
            },
            cursor: m::ListCursor::start(m::ListOrder::OldestFirst),
            limit: 10.try_into().unwrap(),
        },
    )
    .await;
    let actor_b = resolve_session_actor_id(&fixture.host, &org, "peer-b-privacy").await;

    // 1) Internal project + granting project role to actor_b in ws_a.
    let m::ItemRef::Project(project_a) = created(
        call(
            &fixture.host,
            &fixture.caller,
            Some(ws_a.clone()),
            3331,
            m::WorkspaceOperation::CreateProject {
                area_id: area_a.clone(),
                title: name("Internal Project"),
                lead: None,
                description: "Private to ws_a".to_owned().try_into().unwrap(),
            },
        )
        .await,
    ) else {
        panic!("expected project created");
    };
    let _ = call(
        &fixture.host,
        &fixture.caller,
        Some(ws_a.clone()),
        3332,
        m::WorkspaceOperation::GrantProjectRole {
            project_id: project_a.clone(),
            holder: m::ActorRef::Actor(actor_b.clone()),
            role: m::ProjectRole::Advisor,
        },
    )
    .await;

    // 2) Internal work log entry on project_a in ws_a.
    let _ = call(
        &fixture.host,
        &fixture.caller,
        Some(ws_a.clone()),
        3333,
        m::WorkspaceOperation::WorkLogAdd {
            project_id: project_a,
            body: "Internal work log".to_owned().try_into().unwrap(),
            category: m::WorkLogCategory::Log,
            supersedes: None,
            deliverable_id: None,
            tags: vec![],
        },
    )
    .await;

    // 3) Uninvited thread post addressing actor_b in ws_a.
    let uninvited_thread = fixture.thread(3334, area_a).await;
    let _ = call(
        &fixture.host,
        &fixture.caller,
        Some(ws_a.clone()),
        3335,
        m::WorkspaceOperation::ThreadPost {
            thread_id: uninvited_thread,
            body: "Private thread post".to_owned().try_into().unwrap(),
            addressees: vec![m::Addressee::Actor {
                actor_identity_id: actor_b.clone(),
            }],
        },
    )
    .await;

    // Advance clock past notice window and fire alarms: ZERO windows & ZERO notices for actor_b!
    fixture
        .clock
        .advance(Duration::from_secs(900))
        .await
        .unwrap();
    let _ = runtime.after_event().await.unwrap();
    let notice_count = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT COUNT(*) FROM mail_messages WHERE recipient_actor = ? AND message_kind = 'notice'",
            args: vec![text(&actor_b)],
        })
        .await
        .unwrap();
    assert_eq!(
        notice_count.rows,
        vec![vec![SqlValue::Integer(0.try_into().unwrap())]],
        "internal project, internal work log, and uninvited thread must produce zero notices while Active"
    );

    fixture.host.close().await;
}
