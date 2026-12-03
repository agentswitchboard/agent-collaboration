//! Dual-host V1 parity (Workerd DO/SQLite): bilateral collaboration lifecycle, governance,
//! non-person caller refusal, idempotency, persistence reopen, O(1) shared-thread discovery
//! (100 / 1,000 / 10,000 unshared threads + EXPLAIN QUERY PLAN), and privacy.
use super::support::*;
use super::workerd_host::WorkerdHost;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_conformance::signin_fixtures as signed;
use collaboration_central_core::LIST_SHARED_THREADS_BY_INVITED_SQL;
use fleet_identity_protocol::OrganizationId;
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};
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
    host: &WorkerdHost,
    caller: &FixtureCaller,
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

pub(super) async fn seed_allowance_and_session(host: &WorkerdHost, seed: SessionSeed<'_>) {
    let runtime = host.central(seed.organization).await;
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
    host: &WorkerdHost,
    organization: &OrganizationId,
    machine_id: &MachineId,
    workspace_id: &WorkspaceId,
    state: &str,
    now: i64,
) {
    let runtime = host.central(organization).await;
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
        runtime.statement_host().run_batch(batch).await.unwrap(),
        BatchOutcome::Applied { .. }
    ));
}

pub(super) async fn resolve_session_actor_id(
    host: &WorkerdHost,
    organization: &OrganizationId,
    session_name: &str,
) -> m::ActorIdentityId {
    let runtime = host.central(organization).await;
    let actors = runtime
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
    let dir = tempfile::Builder::new()
        .permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700))
        .tempdir()
        .unwrap();
    let clock = Arc::new(HeldClock(AtomicI64::new(FIXTURE_NOW * 1000)));
    let host = WorkerdHost::open_with_persistence(clock.clone(), dir.path())
        .await
        .unwrap();
    let caller = caller();
    seed(&host, &caller).await;
    let ws_a = create_workspace(&host, &caller).await;
    let fixture = Fixture {
        host,
        caller,
        workspace: ws_a.clone(),
        clock: clock.clone(),
    };
    let org = fixture.caller.organization_id.clone();
    let runtime = fixture.host.central(&org).await;

    let ws_b = create_named_workspace(&fixture.host, &fixture.caller, 3001, "Peer Beta").await;
    let ws_c = create_named_workspace(&fixture.host, &fixture.caller, 3002, "Outsider Gamma").await;
    let missing_ws: WorkspaceId = id(3999);
    let owner = person_caller(signed::OWNER);

    // 1. Non-person caller refused.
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

    // 3. Propose ws_b -> ws_a (reversed order to verify canonical pair).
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

    // 4. Idempotent replay & RequestIdReused conflict.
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

    // 5. Self-approval and outsider accept refused.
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
            refusal: WorkspaceCollaborationRefusal::WorkspaceNotInPair { workspace_id: ws_c },
        }
    );

    // 6. Premature thread invite while Proposed refused; peer accept -> Active; valid invite succeeds.
    let area_a = fixture.area(3106).await;
    let thread_a = fixture.thread(3107, area_a).await;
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
    assert!(matches!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Accept {
                    request_id: id(3109),
                    collaboration_id: collab.collaboration_id().clone(),
                    accepting_workspace_id: ws_a.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Accepted { collaboration, .. }
        } if collaboration.state() == WorkspaceCollaborationState::Active
    ));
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
    assert!(matches!(
        runtime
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
            .unwrap(),
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::SharedThreadInvited { .. }
        }
    ));

    // 7. Close and reopen Workerd DO persistence: collaboration & shared thread survive intact!
    fixture.host.close().await;
    let reopened = WorkerdHost::open_with_persistence(clock, dir.path())
        .await
        .unwrap();
    let reopened_runtime = reopened.central(&org).await;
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
                after_thread_id: None,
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

    // 8. Revoke -> terminal Revoked; accept refused; shared threads drop to zero.
    assert!(matches!(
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
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Revoked { collaboration, .. }
        } if collaboration.state() == WorkspaceCollaborationState::Revoked
    ));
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
                after_thread_id: None,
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

#[tokio::test]
async fn o1_shared_thread_discovery_across_100_1000_10000_unshared_threads_and_privacy() {
    let fixture = Fixture::new().await;
    let org = fixture.caller.organization_id.clone();
    let runtime = fixture.host.central(&org).await;
    let owner = person_caller(signed::OWNER);

    let ws_a = fixture.workspace.clone();
    let ws_b = create_named_workspace(&fixture.host, &fixture.caller, 3201, "Invited Peer").await;

    let collab_id = match runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Propose {
                request_id: id(3202),
                proposing_workspace_id: ws_a.clone(),
                peer_workspace_id: ws_b.clone(),
            },
        })
        .await
        .unwrap()
    {
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Proposed { collaboration, .. },
        } => collaboration.collaboration_id().clone(),
        other => panic!("expected Proposed, got {other:?}"),
    };
    assert!(matches!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Accept {
                    request_id: id(3203),
                    collaboration_id: collab_id,
                    accepting_workspace_id: ws_b.clone(),
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Accepted { .. }
        }
    ));

    let area_a = fixture.area(3204).await;
    let invited_t1 = fixture.thread(3205, area_a.clone()).await;
    let invited_t2 = fixture.thread(3206, area_a.clone()).await;
    for (req, thread_id) in [(3207, invited_t1.clone()), (3208, invited_t2.clone())] {
        assert!(matches!(
            runtime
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
                .unwrap(),
            WorkspaceCollaborationResult::Done {
                answer: WorkspaceCollaborationAnswer::SharedThreadInvited { .. }
            }
        ));
    }

    // Bulk-insert unshared threads in ws_a DO SQLite at 100, 1,000, and 10,000 scale.
    let creator_actor = resolve_session_actor_id(&fixture.host, &org, "test-session").await;
    let at = chrono::DateTime::from_timestamp(fixture.host.now_seconds(), 0)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let mut inserted_so_far: i64 = 0;
    for target_total in [100_i64, 1_000_i64, 10_000_i64] {
        let start = inserted_so_far + 1;
        let count = u64::try_from(target_total - inserted_so_far).unwrap();
        let batch = StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "WITH RECURSIVE seq(n) AS (VALUES(?1) UNION ALL SELECT n+1 FROM seq WHERE n < ?2) INSERT INTO workspace_threads (thread_id, area_id, title, creator, state, created_at, updated_at) SELECT printf('01890f2e-7b4c-7cc0-98c4-00aa%08x', n), ?3, printf('Unshared %d', n), ?4, 'open', ?5, ?5 FROM seq",
                    args: vec![
                        SqlValue::Integer(start.try_into().unwrap()),
                        SqlValue::Integer(target_total.try_into().unwrap()),
                        text(&area_a),
                        text(&creator_actor),
                        text(&at),
                    ],
                },
                expect: RowExpectation::Exactly(count),
            }],
            alarm: AlarmUpdate::Unchanged,
        };
        assert!(matches!(
            runtime.workspace_batch(&ws_a, batch).await.unwrap(),
            BatchOutcome::Applied { .. }
        ));
        inserted_so_far = target_total;

        match runtime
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
            .unwrap()
        {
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
                assert_eq!(found, expected);
            }
            other => panic!("expected SharedThreadsListed at {target_total}, got {other:?}"),
        }
    }

    // EXPLAIN QUERY PLAN on real Workerd DO SQLite asserts index lookup with zero SCAN.
    static PLAN_SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let plan_sql: &'static str = PLAN_SQL
        .get_or_init(|| format!("EXPLAIN QUERY PLAN {LIST_SHARED_THREADS_BY_INVITED_SQL}"))
        .as_str();
    let plan = runtime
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
        "expected index workspace_shared_threads_by_invited on Workerd, got {details:?}"
    );
    assert!(
        details.iter().all(|detail| !detail.contains("SCAN")),
        "unexpected full table SCAN on Workerd: {details:?}"
    );

    // Privacy while Active: internal project, work log, uninvited thread produce ZERO notices.
    let machine_b: MachineId = id(3300);
    let enrollment_b = id::<WorkspaceId>(3301).to_string();
    let now_s = fixture.host.now_seconds();
    let sess_b = SessionRef {
        machine_id: machine_b.clone(),
        session_id: "peer-b-privacy".to_owned().try_into().unwrap(),
    };
    let caller_b = machine_caller(
        org.clone(),
        m::Caller::Session(sess_b),
        enrollment_b.clone(),
        now_s,
    );
    seed_enrollment(&fixture.host, &caller_b, "[]", now_s).await;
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
    let _ = call(
        &fixture.host,
        &caller_b,
        Some(ws_b),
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
    let uninvited_thread = fixture.thread(3334, area_a).await;
    let _ = call(
        &fixture.host,
        &fixture.caller,
        Some(ws_a),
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

    fixture.clock.0.fetch_add(900_000, Ordering::SeqCst);
    let _ = runtime.after_event().await.unwrap();
    let notice_count = runtime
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
