//! Shared fixture rows and calls for the workspace collaboration cases on
//! the Tokio host, and the hidden-collaboration comparison (DA-R2).
use super::support::*;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};
use collaboration_central_tokio::TokioWorkspaceHost;
use fleet_identity_protocol::OrganizationId;
use workspace_ids::{MachineId, PersonId, RequestId, WorkspaceCollaborationId, WorkspaceId};
use workspace_model as m;
use workspace_model::workspace_collaboration_wire::{
    CollaborationCaller, WorkspaceCollaborationCommand, WorkspaceCollaborationOperation,
    WorkspaceCollaborationRefusal, WorkspaceCollaborationResult,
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
                sql: "INSERT INTO actor_machine_sessions (central_session_id, launch_machine_id, launch_enrollment_id, launch_agent_session_id, current_machine_id, current_enrollment_id, current_agent_session_id, attachment_generation, workspace_id, agent_program, session_kind, creator_kind, creator_actor_id, secret_hash, secret_binding_state, session_state, registered_at, settled_cause, settled_at, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?2, ?3, ?4, 1, ?5, 'codex', 'ordinary', 'operator', NULL, 'QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQg', 'confirmed', 'active', ?6, NULL, NULL, ?7, ?8)",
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

/// Accept or Revoke, the two calls that name one stored collaboration.
#[derive(Clone, Copy)]
pub(super) enum PairCall {
    Accept,
    Revoke,
}

/// DA-R2, DA-R7: an acting workspace outside the collaboration's pair learns
/// nothing about it. The record answers exactly like an ID that does not
/// exist, fresh, on replay, and under an operation ID (`retained`) that
/// already has a retained entry in the request log: scope is checked before
/// the log, so the retained entry never surfaces as `RequestIdReused` or as
/// its answer. No call writes a collaboration or a request-log row.
pub(super) async fn assert_collaboration_hidden_from(
    runtime: &collaboration_central_core::WorkspaceRuntime<
        collaboration_central_tokio::ObjectStorage,
        collaboration_central_tokio::TokioWorkspaceStores,
    >,
    caller: &CollaborationCaller,
    call: PairCall,
    collaboration_id: &WorkspaceCollaborationId,
    outsider: &WorkspaceId,
    request: u32,
    retained: u32,
) {
    let retained = &id::<RequestId>(retained);
    let rows = |sql: &'static str| async move {
        runtime
            .runtime()
            .statement_host()
            .read(Statement { sql, args: vec![] })
            .await
            .unwrap()
            .rows
    };
    const COLLABORATIONS: &str = "SELECT * FROM workspace_collaborations ORDER BY collaboration_id";
    const REQUEST_LOG: &str = "SELECT * FROM runtime_request_log ORDER BY request_id";
    let before = (rows(COLLABORATIONS).await, rows(REQUEST_LOG).await);
    let retained_rows = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT request_id FROM runtime_request_log WHERE request_id = ?",
            args: vec![text(retained)],
        })
        .await
        .unwrap()
        .rows;
    assert_eq!(
        retained_rows.len(),
        1,
        "the reused operation ID must already have a retained entry"
    );
    let missing: WorkspaceCollaborationId = id(request + 0x8000);
    for (target, request_id) in [
        (collaboration_id, id::<RequestId>(request)),
        (collaboration_id, retained.clone()),
        (&missing, id::<RequestId>(request + 0x4000)),
        (&missing, retained.clone()),
    ] {
        let operation = match call {
            PairCall::Accept => WorkspaceCollaborationOperation::Accept {
                request_id: request_id.clone(),
                collaboration_id: target.clone(),
                accepting_workspace_id: outsider.clone(),
            },
            PairCall::Revoke => WorkspaceCollaborationOperation::Revoke {
                request_id: request_id.clone(),
                collaboration_id: target.clone(),
                revoking_workspace_id: outsider.clone(),
            },
        };
        // The call, then its replay under the same operation ID.
        for _ in 0..2 {
            let result = runtime
                .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                    caller: caller.clone(),
                    operation: operation.clone(),
                })
                .await
                .unwrap();
            assert_eq!(
                result,
                WorkspaceCollaborationResult::Refused {
                    refusal: WorkspaceCollaborationRefusal::CollaborationNotFound {
                        collaboration_id: target.clone(),
                    },
                },
                "an outsider must see the record like a missing ID, under {request_id}"
            );
        }
    }
    assert_eq!(
        (rows(COLLABORATIONS).await, rows(REQUEST_LOG).await),
        before,
        "a hidden refusal wrote"
    );
}
