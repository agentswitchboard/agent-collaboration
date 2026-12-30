//! Dual-host V1 regression helpers (Tokio) for Reviewer blocking findings 1, 2, 3, and 4:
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
use fleet_contracts::mail_link::{
    WELCOME_PAGE_SIZE, WelcomeDeliveryPage, WindowedDelivery, WindowedDeliveryDecision,
};
use router_clock::RuntimeClock;
use std::collections::BTreeSet;
use std::time::Duration;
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

/// Finding 1 (Tokio): CP1 & CP3 fail closed on mixed registration in BOTH directions:
/// `(Some(sender_ws), None)` and `(None, Some(recipient_ws))`.
pub(super) async fn verify_mixed_registration_cp1_and_cp3() {
    let mut pair = CrossWorkspacePair::setup(6100).await;
    let org = pair.fixture.caller.organization_id().clone();
    let runtime = pair.fixture.host.central(&org).await.unwrap();
    let now_s = pair.fixture.clock.utc_now().timestamp();

    // Unregistered machine/session (enrolled in login_machines, ZERO actor_machine_sessions row).
    let unreg_machine: MachineId = id(6190);
    let unreg_enrollment = id::<WorkspaceId>(6191).to_string();
    seed_machine_for(&pair.fixture.host, &org, &unreg_machine, 6191, now_s).await;
    let unreg_sess = SessionRef {
        machine_id: unreg_machine.clone(),
        session_id: "sess-unreg-6100".to_owned().try_into().unwrap(),
    };
    let unreg_caller = authenticated(
        &pair.fixture.host,
        m::Caller::Session(unreg_sess.clone()),
        &unreg_enrollment,
        now_s,
    )
    .await;

    // CP1 direction 1: registered sender -> unregistered recipient MUST be refused.
    let reg_to_unreg = runtime
        .request_central(
            &pair.caller_a,
            CentralMailRequest {
                request_id: id(6192),
                operation: CentralMailOperation::SendMessage {
                    to: unreg_sess.clone(),
                    body: "Mixed reg->unreg blocked".to_owned().try_into().unwrap(),
                    delivery: MessageDelivery::Auto,
                    reply_to: None,
                    sent_at: pair.fixture.clock.utc_now(),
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
    let unreg_to_reg = runtime
        .request_central(
            &unreg_caller,
            CentralMailRequest {
                request_id: id(6193),
                operation: CentralMailOperation::SendMessage {
                    to: pair.sess_b.clone(),
                    body: "Mixed unreg->reg blocked".to_owned().try_into().unwrap(),
                    delivery: MessageDelivery::Auto,
                    reply_to: None,
                    sent_at: pair.fixture.clock.utc_now(),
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
        "CP1 must refuse unregistered -> registered direct send"
    );
    assert_eq!(pair.mail_count_for_b("direct").await, 0);

    // CP3 mixed registration: enqueue while both registered & active, then remove one side at a time.
    let CentralMailResult::Done(CentralMailAnswer::Queued { message_id }) =
        pair.send_direct(6194, "Queued while both registered").await
    else {
        panic!("expected queued direct message while both registered");
    };
    let attachment = pair.caller_b.connection().attachment();
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &message_id)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ready(_)
    ));

    let sender = runtime.runtime().statement_host().read(Statement {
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
            .runtime()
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
        runtime.windowed_welcome_page(&attachment, None).await,
        Ok(WelcomeDeliveryPage::Ready(offers)) if offers.is_empty()
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &message_id)
            .await,
        Ok(WindowedDeliveryDecision::Ineligible)
    ));

    // CP3 direction 2: restore sender, unregister recipient `(Some(sender_ws), None)` -> BLOCKED.
    let restore_at = chrono::DateTime::from_timestamp(now_s, 0)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    assert!(matches!(
        runtime
            .runtime()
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
    let WelcomeDeliveryPage::Ready(rows) = runtime
        .windowed_welcome_page(&attachment, None)
        .await
        .unwrap()
    else {
        panic!("expected Ready empty welcome page for unregistered recipient");
    };
    assert!(
        !rows.iter().any(|r| r.message.message_id == message_id),
        "CP3 welcome page must block (Some, None) mixed-registration direct mail"
    );
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &message_id)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ineligible
    ));

    pair.refresh_callers().await;
    pair.close().await;
}

/// Finding 3 (Tokio): CP2 & CP3 block `WorkLogEntry` and `Project` notices even when they carry an
/// invited `thread_id` (and even when mixed into a batch alongside a valid invited-thread `Post`).
#[path = "private_notices/private_item_notices.rs"]
mod private_item_notices;
pub(super) use private_item_notices::verify_cp2_and_cp3_private_items_with_invited_thread_id;
/// Finding 2 (Tokio): With 252 queued rows (row 1 blocked by CP3 + 251 eligible rows),
/// the caller welcome-page loop (`count < WELCOME_PAGE_SIZE`) reaches rows 251 and 252 with
/// zero drops, zero duplicates, and never offers the blocked row.
pub(super) async fn verify_cp3_welcome_page_over_250_with_blocked_rows() {
    let mut pair = CrossWorkspacePair::setup(6300).await;
    let org = pair.fixture.caller.organization_id().clone();
    let runtime = pair.fixture.host.central(&org).await.unwrap();

    // Row #1 (earliest UUIDv7): cross-workspace direct message that will be blocked after revoke.
    let CentralMailResult::Done(CentralMailAnswer::Queued {
        message_id: blocked_id,
    }) = pair
        .send_direct(6390, "Row 1 blocked by CP3 after revoke")
        .await
    else {
        panic!("expected queued direct message");
    };

    // Rows #2..=#252 (251 eligible same-workspace notices strictly after blocked_id).
    let now_ts = pair.fixture.clock.utc_now();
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
        assert!(
            msg_id.as_str() > blocked_id.as_str(),
            "eligible row {idx} must sort strictly after blocked_id"
        );
        let item = build_notice_item(
            pair.ws_b.clone(),
            None,
            id::<ChangeId>(6400 + u32::try_from(idx).unwrap()),
            m::ItemRef::Project(id::<ProjectId>(6700 + u32::try_from(idx).unwrap())),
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
                .runtime()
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

    // Revoke ws_a <-> ws_b collaboration so row #1 is blocked by CP3 while rows #2..=#252 stay eligible.
    pair.revoke_collaboration(6391).await;
    pair.refresh_callers().await;

    // Exercise the exact caller welcome pagination loop from workspace_link_io.rs:146-170.
    let attachment = pair.caller_b.connection().attachment();
    let mut cursor = None;
    let mut delivered = Vec::new();
    let mut page_sizes = Vec::new();
    loop {
        let WelcomeDeliveryPage::Ready(rows) = runtime
            .windowed_welcome_page(&attachment, cursor.as_ref())
            .await
            .unwrap()
        else {
            panic!("expected Ready welcome page");
        };
        cursor = rows.last().map(WindowedDelivery::cursor);
        let count = rows.len();
        page_sizes.push(count);
        delivered.extend(rows.into_iter().map(|row| row.message.message_id));
        if count < WELCOME_PAGE_SIZE {
            break;
        }
    }

    assert_eq!(
        page_sizes,
        vec![WELCOME_PAGE_SIZE, 1],
        "first page must refill to full WELCOME_PAGE_SIZE (250) so row 252 is never stranded"
    );
    assert!(
        !delivered.contains(&blocked_id),
        "blocked row #1 must never be offered"
    );
    assert_eq!(delivered.len(), eligible_ids.len());
    let unique: BTreeSet<_> = delivered.iter().cloned().collect();
    assert_eq!(
        unique.len(),
        eligible_ids.len(),
        "welcome loop must produce zero duplicates"
    );
    assert_eq!(
        delivered, eligible_ids,
        "all 251 eligible rows (including row 251 & 252) must be delivered"
    );

    pair.close().await;
}

/// Finding 4 (Tokio): Missing acceptance metadata and unknown states block delivery
/// and surface as corruption on send and shared-thread discovery.
pub(super) async fn verify_corrupt_collaboration_rows_rejected_by_checkpoints_and_discovery() {
    let pair = CrossWorkspacePair::setup(6900).await;
    let org = pair.fixture.caller.organization_id().clone();
    let runtime = pair.fixture.host.central(&org).await.unwrap();
    let owner = person_caller(signed::OWNER);

    // Queue an in-flight direct message while healthy so CP3 has a live row to re-evaluate.
    let CentralMailResult::Done(CentralMailAnswer::Queued {
        message_id: direct_id,
    }) = pair.send_direct(6990, "In-flight before corruption").await
    else {
        panic!("expected queued direct message");
    };
    let attachment = pair.caller_b.connection().attachment();

    // Case A: Malformed `active` row (valid synthetic UUIDv7s, missing acceptance metadata).
    assert!(matches!(
        runtime
            .runtime()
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

    // CP1 must fail with Corrupt (never admit malformed active row).
    let cp1_err = runtime
        .request_central(
            &pair.caller_a,
            CentralMailRequest {
                request_id: id(6991),
                operation: CentralMailOperation::SendMessage {
                    to: pair.sess_b.clone(),
                    body: "Blocked by malformed active row"
                        .to_owned()
                        .try_into()
                        .unwrap(),
                    delivery: MessageDelivery::Auto,
                    reply_to: None,
                    sent_at: pair.fixture.clock.utc_now(),
                },
            },
        )
        .await;
    assert!(
        matches!(cp1_err, Err(StoreFailure::Corrupt { .. })),
        "CP1 must fail with StoreFailure::Corrupt on malformed active row, got {cp1_err:?}"
    );
    assert_eq!(pair.mail_count_for_b("direct").await, 1);

    // CP3 isolates the malformed row on both delivery paths.
    assert!(matches!(
        runtime.windowed_welcome_page(&attachment, None).await,
        Ok(WelcomeDeliveryPage::Ready(offers)) if offers.is_empty()
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &direct_id)
            .await,
        Ok(WindowedDeliveryDecision::Ineligible)
    ));

    // Discovery (`ListSharedThreads`) must fail with Corrupt for both invited and host workspaces.
    for ws in [&pair.ws_b, &pair.ws_a] {
        let list_err = runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::ListSharedThreads {
                    workspace_id: ws.clone(),
                    peer_workspace_id: None,
                    limit: CollaborationPageLimit::default(),
                    after: None,
                },
            })
            .await;
        assert!(
            matches!(list_err, Err(StoreFailure::Corrupt { .. })),
            "ListSharedThreads must fail with StoreFailure::Corrupt on malformed active row, got {list_err:?}"
        );
    }

    // Case B applies the same checks to an unknown state.
    assert!(matches!(
        runtime
            .runtime()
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
        runtime
            .request_central(
                &pair.caller_a,
                CentralMailRequest {
                    request_id: id(6992),
                    operation: CentralMailOperation::SendMessage {
                        to: pair.sess_b.clone(),
                        body: "Blocked by unknown state".to_owned().try_into().unwrap(),
                        delivery: MessageDelivery::Auto,
                        reply_to: None,
                        sent_at: pair.fixture.clock.utc_now(),
                    },
                },
            )
            .await,
        Err(StoreFailure::Corrupt { .. })
    ));
    assert!(matches!(
        runtime.windowed_welcome_page(&attachment, None).await,
        Ok(WelcomeDeliveryPage::Ready(offers)) if offers.is_empty()
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &direct_id)
            .await,
        Ok(WindowedDeliveryDecision::Ineligible)
    ));
    for ws in [&pair.ws_b, &pair.ws_a] {
        let list_err = runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::ListSharedThreads {
                    workspace_id: ws.clone(),
                    peer_workspace_id: None,
                    limit: CollaborationPageLimit::default(),
                    after: None,
                },
            })
            .await;
        assert!(
            matches!(list_err, Err(StoreFailure::Corrupt { .. })),
            "ListSharedThreads must fail with StoreFailure::Corrupt on unknown state, got {list_err:?}"
        );
    }

    pair.close().await;
}
