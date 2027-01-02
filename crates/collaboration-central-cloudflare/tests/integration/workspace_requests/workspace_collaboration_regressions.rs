//! Dual-host V1 regression helpers (Workerd DO/SQLite) for Reviewer blocking findings 1, 2, 3, and 4:
//! - Finding 1: CP1 & CP3 fail closed on mixed registration (`(Some, None)` and `(None, Some)`).
//! - Finding 2: CP3 welcome pagination >250 rows with a blocked row in raw page 1 never strands row 251+.
//! - Finding 3: CP2 & CP3 never let an invited `thread_id` upgrade `WorkLogEntry` or `Project` items.
//! - Finding 4: CP1 and `ListSharedThreads` report corrupt collaboration rows.
//!   CP3 excludes affected messages from welcome and direct offers.
use super::support::*;
use super::workspace_collaboration::person_caller;
use super::workspace_collaboration_checkpoints::CrossWorkspacePair;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use collaboration_central_conformance::signin_fixtures as signed;
use fleet_contracts::mail_link::WELCOME_PAGE_SIZE;
use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use workspace_ids::{
    ChangeId, MachineId, MessageId, PostId, ProjectId, SessionRef, ThreadId, WorkspaceId,
};
use workspace_model as m;
use workspace_model::central_mail::{
    CentralMailAnswer, CentralMailOperation, CentralMailRefusal, CentralMailRequest,
    CentralMailResult, MessageBody, MessageDelivery, MessageSender, NoticeItem,
};
use workspace_model::workspace_collaboration_wire::{
    CollaborationPageLimit, WorkspaceCollaborationCommand, WorkspaceCollaborationOperation,
};

fn build_notice_item(
    workspace_id: WorkspaceId,
    thread_id: Option<ThreadId>,
    change_id: ChangeId,
    item: m::ItemRef,
    actor: m::ActorIdentityId,
    event: m::ChangeEvent,
) -> NoticeItem {
    NoticeItem {
        workspace_id,
        thread_id,
        change_id,
        position: m::ChangePosition::try_from(1_u64).unwrap(),
        item,
        actor,
        event,
    }
}

fn insert_notice_statement(
    message_id: &MessageId,
    target: &SessionRef,
    recipient_actor: &m::ActorIdentityId,
    body: &MessageBody,
    created_at: &str,
    delivery_window_ends_at: &str,
) -> GuardedStatement {
    let MessageBody::Notice { items } = body else {
        panic!("expected Notice body");
    };
    let first = items.first().expect("notice must have at least one item");
    let sender_json = serde_json::to_string(&MessageSender::Central).unwrap();
    let target_json = serde_json::to_string(target).unwrap();
    let body_json = serde_json::to_string(body).unwrap();
    let source_thread = first.thread_id.as_ref().map_or(SqlValue::Null, text);
    GuardedStatement {
        statement: Statement {
            sql: "INSERT INTO mail_messages(message_id,sender,target_machine_id,target_session,message_kind,body,state,source_change_id,recipient_actor,source_workspace_id,source_thread_id,created_at,updated_at,delivery_window_ends_at) VALUES (?,?,?,?,'notice',?,'queued',?,?,?,?,?,?,?)",
            args: vec![
                text(message_id),
                text(&sender_json),
                text(&target.machine_id),
                text(&target_json),
                text(&body_json),
                text(&first.change_id),
                text(recipient_actor),
                text(&first.workspace_id),
                source_thread,
                text(created_at),
                text(created_at),
                text(delivery_window_ends_at),
            ],
        },
        expect: RowExpectation::Exactly(1),
    }
}

/// Finding 1 (Workerd): CP1 & CP3 fail closed on mixed registration in BOTH directions.
pub(super) async fn verify_mixed_registration_cp1_and_cp3() {
    let mut pair = CrossWorkspacePair::setup(7100).await;
    let org = pair.fixture.caller.organization_id.clone();
    let runtime = pair.fixture.host.central(&org).await;
    let now_s = pair.fixture.host.now_seconds();
    let now = chrono::DateTime::from_timestamp_millis(pair.fixture.clock.0.load(Ordering::SeqCst))
        .unwrap();

    // Unregistered machine/session (enrolled in login_machines, ZERO actor_machine_sessions row).
    let unreg_machine: MachineId = id(7190);
    let unreg_enrollment = id::<WorkspaceId>(7191).to_string();
    let unreg_sess = SessionRef {
        machine_id: unreg_machine.clone(),
        session_id: "sess-unreg-7100".to_owned().try_into().unwrap(),
    };
    let unreg_caller = machine_caller(
        org.clone(),
        m::Caller::Session(unreg_sess.clone()),
        unreg_enrollment,
        now_s,
    );
    seed_enrollment(&pair.fixture.host, &unreg_caller, "[]", now_s).await;

    // CP1 direction 1: registered sender -> unregistered recipient MUST be refused.
    let reg_to_unreg = pair
        .fixture
        .host
        .request_central(
            &pair.caller_a,
            CentralMailRequest {
                request_id: id(7192),
                operation: CentralMailOperation::SendMessage {
                    to: unreg_sess.clone(),
                    body: "Workerd reg->unreg blocked".to_owned().try_into().unwrap(),
                    delivery: MessageDelivery::Auto,
                    reply_to: None,
                    sent_at: now,
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(
        reg_to_unreg,
        CentralMailResult::Refused(CentralMailRefusal::UnknownSession { target: unreg_sess }),
        "recipient admission must refuse before the registered-to-unregistered send reaches CP1"
    );

    // CP1 direction 2: unregistered sender -> registered recipient MUST be refused.
    let unreg_to_reg = pair
        .fixture
        .host
        .request_central(
            &unreg_caller,
            CentralMailRequest {
                request_id: id(7193),
                operation: CentralMailOperation::SendMessage {
                    to: pair.sess_b.clone(),
                    body: "Workerd unreg->reg blocked".to_owned().try_into().unwrap(),
                    delivery: MessageDelivery::Auto,
                    reply_to: None,
                    sent_at: now,
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(
        unreg_to_reg,
        CentralMailResult::Refused(CentralMailRefusal::Workspace(
            m::RefusalReason::WorkspaceNotAllowed
        )),
        "Workerd CP1 must refuse unregistered -> registered direct send"
    );
    assert_eq!(pair.mail_count_for_b("direct").await, 0);

    // CP3 mixed registration: queue while both registered & active, then remove one side at a time.
    let CentralMailResult::Done(CentralMailAnswer::Queued { message_id }) = pair
        .send_direct(7194, "Workerd queued while both registered")
        .await
    else {
        panic!("expected queued direct message while both registered");
    };
    assert_eq!(
        runtime
            .prepare_windowed_delivery_status(&pair.caller_b.token, &message_id)
            .await
            .unwrap(),
        "ready"
    );

    let sender = runtime.read(Statement {
        sql: "SELECT central_session_id FROM actor_machine_sessions WHERE current_machine_id=? AND current_agent_session_id=?",
        args: vec![text(&pair.sess_a.machine_id), text(pair.sess_a.session_id.as_str())],
    }).await.unwrap();
    let [row] = sender.rows.as_slice() else {
        panic!("expected the accepted message's canonical sender");
    };
    let [SqlValue::Text(restored_central_session_id)] = row.as_slice() else {
        panic!("expected the sender's immutable id");
    };
    // R0-7 isolates the missing sender so both offer paths skip the row and the link stays open.
    assert!(matches!(
        runtime
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![GuardedStatement {
                    statement: Statement {
                        sql: "DELETE FROM actor_machine_sessions WHERE current_machine_id = ? AND current_agent_session_id = ?",
                        args: vec![
                            text(&pair.sess_a.machine_id),
                            text(pair.sess_a.session_id.as_str()),
                        ],
                    },
                    expect: RowExpectation::Exactly(1),
                }],
                alarm: AlarmUpdate::Unchanged,
            })
            .await
            .unwrap(),
        BatchOutcome::Applied { .. }
    ));
    assert!(matches!(
        runtime.windowed_welcome_ids(&pair.caller_b.token).await,
        Ok(Some(ids)) if ids.is_empty()
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery_status(&pair.caller_b.token, &message_id)
            .await,
        Ok(ref status) if status == "ineligible"
    ));

    // CP3 direction 2: restore sender, unregister recipient `(Some(sender_ws), None)` -> BLOCKED.
    let restore_at = chrono::DateTime::from_timestamp(now_s, 0)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    assert!(matches!(
        runtime
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![
                    GuardedStatement {
                        statement: Statement {
                            sql: "INSERT INTO actor_machine_sessions (central_session_id, launch_machine_id, launch_enrollment_id, launch_agent_session_id, current_machine_id, current_enrollment_id, current_agent_session_id, attachment_generation, workspace_id, agent_program, session_kind, creator_kind, creator_actor_id, secret_hash, secret_binding_state, session_state, registered_at, settled_cause, settled_at, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?2, ?3, ?4, 1, ?5, 'codex', 'ordinary', 'operator', NULL, 'QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkI', 'confirmed', 'active', ?6, NULL, NULL, ?7, ?8)",
                            args: vec![
                                text(restored_central_session_id),
                                text(&pair.machine_a),
                                text(&pair.enrollment_a),
                                text(pair.sess_a.session_id.as_str()),
                                text(&pair.ws_a),
                                text(&restore_at),
                                text(&restore_at),
                                text(&restore_at),
                            ],
                        },
                        expect: RowExpectation::Exactly(1),
                    },
                    GuardedStatement {
                        statement: Statement {
                            sql: "DELETE FROM actor_machine_sessions WHERE current_machine_id = ? AND current_agent_session_id = ?",
                            args: vec![
                                text(&pair.sess_b.machine_id),
                                text(pair.sess_b.session_id.as_str()),
                            ],
                        },
                        expect: RowExpectation::Exactly(1),
                    },
                ],
                alarm: AlarmUpdate::Unchanged,
            })
            .await
            .unwrap(),
        BatchOutcome::Applied { .. }
    ));
    let ids = runtime
        .windowed_welcome_ids(&pair.caller_b.token)
        .await
        .unwrap()
        .expect("expected Ready welcome page");
    assert!(!ids.contains(&message_id));
    assert_eq!(
        runtime
            .prepare_windowed_delivery_status(&pair.caller_b.token, &message_id)
            .await
            .unwrap(),
        "ineligible"
    );

    pair.refresh_callers();
    pair.close().await;
}

/// Finding 3 (Workerd): CP2 & CP3 block `WorkLogEntry` and `Project` notices even when they carry
/// an invited `thread_id` (including mixed batches alongside a valid invited-thread `Post`).
#[path = "private_notices/private_item_notices.rs"]
mod private_item_notices;
pub(super) use private_item_notices::verify_cp2_and_cp3_private_items_with_invited_thread_id;
/// Finding 2 (Workerd): With 252 queued rows (row 1 blocked by CP3 + 251 eligible rows),
/// Workerd's `WELCOME_PAGE_SIZE = 250` welcome pagination loop reaches rows 251 and 252 with
/// zero drops, zero duplicates, and never offers the blocked row.
pub(super) async fn verify_cp3_welcome_page_over_250_with_blocked_rows() {
    let mut pair = CrossWorkspacePair::setup(7300).await;
    let org = pair.fixture.caller.organization_id.clone();
    let runtime = pair.fixture.host.central(&org).await;

    let CentralMailResult::Done(CentralMailAnswer::Queued {
        message_id: blocked_id,
    }) = pair
        .send_direct(7390, "Workerd row 1 blocked by CP3 after revoke")
        .await
    else {
        panic!("expected queued direct message");
    };

    let now_ts =
        chrono::DateTime::from_timestamp_millis(pair.fixture.clock.0.load(Ordering::SeqCst))
            .unwrap();
    let created_str = now_ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let window_end_str =
        (now_ts + chrono::Duration::hours(24)).to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let base_secs = u64::try_from(now_ts.timestamp() + 60).unwrap();

    let mut eligible_ids = Vec::with_capacity(WELCOME_PAGE_SIZE + 1);
    let mut statements = Vec::with_capacity(WELCOME_PAGE_SIZE + 1);
    for idx in 0..(WELCOME_PAGE_SIZE + 1) {
        let secs = base_secs + u64::try_from(idx / 500).unwrap();
        let nanos = u32::try_from((idx % 500) * 1_000_000).unwrap();
        let msg_id: MessageId =
            uuid::Uuid::new_v7(uuid::Timestamp::from_unix(uuid::NoContext, secs, nanos))
                .to_string()
                .parse()
                .unwrap();
        assert!(msg_id.as_str() > blocked_id.as_str());
        let item = build_notice_item(
            pair.ws_b.clone(),
            None,
            id::<ChangeId>(7400 + u32::try_from(idx).unwrap()),
            m::ItemRef::Project(id::<ProjectId>(7700 + u32::try_from(idx).unwrap())),
            pair.actor_b.clone(),
            m::ChangeEvent::Created,
        );
        statements.push(insert_notice_statement(
            &msg_id,
            &pair.sess_b,
            &pair.actor_b,
            &MessageBody::Notice { items: vec![item] },
            &created_str,
            &window_end_str,
        ));
        eligible_ids.push(msg_id);
    }
    for chunk in statements.chunks(100) {
        assert!(matches!(
            runtime
                .statement_host()
                .run_batch(StatementBatch {
                    statements: chunk.to_vec(),
                    alarm: AlarmUpdate::Unchanged,
                })
                .await
                .unwrap(),
            BatchOutcome::Applied { .. }
        ));
    }

    pair.revoke_collaboration(7391).await;
    pair.refresh_callers();

    // Workerd `/test/windowed-welcome-ids` executes the exact WELCOME_PAGE_SIZE = 250 pagination
    // loop from workspace_machine_link_io.rs:115-141.
    let delivered = runtime
        .windowed_welcome_ids(&pair.caller_b.token)
        .await
        .unwrap()
        .expect("expected Ready welcome page");
    assert!(!delivered.contains(&blocked_id));
    assert_eq!(delivered.len(), eligible_ids.len());
    let unique: BTreeSet<_> = delivered.iter().cloned().collect();
    assert_eq!(unique.len(), eligible_ids.len());
    assert_eq!(delivered, eligible_ids);

    pair.close().await;
}

/// Finding 4 (Workerd): Missing acceptance metadata and unknown states block delivery
/// and surface as corruption on send and shared-thread discovery.
pub(super) async fn verify_corrupt_collaboration_rows_rejected_by_checkpoints_and_discovery() {
    let pair = CrossWorkspacePair::setup(7900).await;
    let org = pair.fixture.caller.organization_id.clone();
    let runtime = pair.fixture.host.central(&org).await;
    let owner = person_caller(signed::OWNER);
    let now = chrono::DateTime::from_timestamp_millis(pair.fixture.clock.0.load(Ordering::SeqCst))
        .unwrap();

    let CentralMailResult::Done(CentralMailAnswer::Queued {
        message_id: direct_id,
    }) = pair
        .send_direct(7990, "Workerd in-flight before corruption")
        .await
    else {
        panic!("expected queued direct message");
    };

    // Case A: Malformed `active` row missing acceptance metadata.
    assert!(matches!(
        runtime
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![GuardedStatement {
                    statement: Statement {
                        sql: "UPDATE workspace_collaborations SET accepted_by_workspace_id = NULL, accepted_by_person_id = NULL, accepted_at = NULL WHERE collaboration_id = ?",
                        args: vec![text(&pair.collab_id)],
                    },
                    expect: RowExpectation::Exactly(1),
                }],
                alarm: AlarmUpdate::Unchanged,
            })
            .await
            .unwrap(),
        BatchOutcome::Applied { .. }
    ));

    assert!(matches!(
        pair.fixture
            .host
            .request_central(
                &pair.caller_a,
                CentralMailRequest {
                    request_id: id(7991),
                    operation: CentralMailOperation::SendMessage {
                        to: pair.sess_b.clone(),
                        body: "Workerd blocked by malformed active row"
                            .to_owned()
                            .try_into()
                            .unwrap(),
                        delivery: MessageDelivery::Auto,
                        reply_to: None,
                        sent_at: now,
                    },
                },
            )
            .await,
        Err(StoreFailure::Corrupt { .. })
    ));
    assert_eq!(pair.mail_count_for_b("direct").await, 1);
    assert!(matches!(
        runtime.windowed_welcome_ids(&pair.caller_b.token).await,
        Ok(Some(ids)) if ids.is_empty()
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery_status(&pair.caller_b.token, &direct_id)
            .await,
        Ok(ref status) if status == "ineligible"
    ));
    for ws in [&pair.ws_b, &pair.ws_a] {
        assert!(matches!(
            runtime
                .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                    caller: owner.clone(),
                    operation: WorkspaceCollaborationOperation::ListSharedThreads {
                        workspace_id: ws.clone(),
                        peer_workspace_id: None,
                        limit: CollaborationPageLimit::default(),
                        after: None,
                    },
                })
                .await,
            Err(StoreFailure::Corrupt { .. })
        ));
    }

    // Case B: Unknown `state` string ('bogus_state').
    assert!(matches!(
        runtime
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![GuardedStatement {
                    statement: Statement {
                        sql: "UPDATE workspace_collaborations SET state = 'bogus_state' WHERE collaboration_id = ?",
                        args: vec![text(&pair.collab_id)],
                    },
                    expect: RowExpectation::Exactly(1),
                }],
                alarm: AlarmUpdate::Unchanged,
            })
            .await
            .unwrap(),
        BatchOutcome::Applied { .. }
    ));

    assert!(matches!(
        pair.fixture
            .host
            .request_central(
                &pair.caller_a,
                CentralMailRequest {
                    request_id: id(7992),
                    operation: CentralMailOperation::SendMessage {
                        to: pair.sess_b.clone(),
                        body: "Workerd blocked by unknown state"
                            .to_owned()
                            .try_into()
                            .unwrap(),
                        delivery: MessageDelivery::Auto,
                        reply_to: None,
                        sent_at: now,
                    },
                },
            )
            .await,
        Err(StoreFailure::Corrupt { .. })
    ));
    assert!(matches!(
        runtime.windowed_welcome_ids(&pair.caller_b.token).await,
        Ok(Some(ids)) if ids.is_empty()
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery_status(&pair.caller_b.token, &direct_id)
            .await,
        Ok(ref status) if status == "ineligible"
    ));
    for ws in [&pair.ws_b, &pair.ws_a] {
        assert!(matches!(
            runtime
                .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                    caller: owner.clone(),
                    operation: WorkspaceCollaborationOperation::ListSharedThreads {
                        workspace_id: ws.clone(),
                        peer_workspace_id: None,
                        limit: CollaborationPageLimit::default(),
                        after: None,
                    },
                })
                .await,
            Err(StoreFailure::Corrupt { .. })
        ));
    }

    pair.close().await;
}
