//! Dual-host V1 regression helpers (Tokio) for Reviewer blocking findings 1, 2, 3, and 4:
//! - Finding 1: CP1 & CP3 fail closed on mixed registration (`(Some, None)` and `(None, Some)`).
//! - Finding 2: CP3 welcome pagination >250 rows with a blocked row in raw page 1 never strands row 251+.
//! - Finding 3: CP2 & CP3 never let an invited `thread_id` upgrade `WorkLogEntry` or `Project` items.
//! - Finding 4: Malformed `active` collaboration rows (missing acceptance metadata) and unknown `state`
//!   strings fail with `StoreFailure::Corrupt` across CP1, CP3, and `ListSharedThreads` discovery.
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
        CentralMailResult::Refused(CentralMailRefusal::Workspace(
            m::RefusalReason::WorkspaceNotAllowed
        )),
        "CP1 must refuse registered -> unregistered direct send"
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

    // CP3 direction 1: sender unregistered `(None, Some(recipient_ws))` -> BLOCKED.
    assert!(matches!(
        runtime
            .runtime()
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![GuardedStatement {
                    statement: Statement {
                        sql: "DELETE FROM actor_machine_sessions WHERE machine_id = ? AND agent_session_id = ?",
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
    let WelcomeDeliveryPage::Ready(rows) = runtime
        .windowed_welcome_page(&attachment, None)
        .await
        .unwrap()
    else {
        panic!("expected Ready empty welcome page for unregistered sender");
    };
    assert!(
        !rows.iter().any(|r| r.message.message_id == message_id),
        "CP3 welcome page must block (None, Some) mixed-registration direct mail"
    );
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &message_id)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ineligible
    ));

    // CP3 direction 2: restore sender, unregister recipient `(Some(sender_ws), None)` -> BLOCKED.
    let restore_at = chrono::DateTime::from_timestamp(now_s, 0)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let restored_central_session_id = id::<workspace_ids::CentralSessionId>(6195);
    assert!(matches!(
        runtime
            .runtime()
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![
                    GuardedStatement {
                        statement: Statement {
                            sql: "INSERT INTO actor_identities (actor_id, actor_kind, notice_cadence, created_at, updated_at) VALUES (?, 'agent_session', 'm15', ?, ?)",
                            args: vec![
                                text(&restored_central_session_id),
                                text(&restore_at),
                                text(&restore_at),
                            ],
                        },
                        expect: RowExpectation::Exactly(1),
                    },
                    GuardedStatement {
                        statement: Statement {
                            sql: "INSERT INTO actor_machine_sessions (central_session_id, machine_id, enrollment_id, agent_session_id, workspace_id, agent_program, session_kind, creator_kind, creator_actor_id, secret_hash, secret_binding_state, session_state, registered_at, settled_cause, settled_at, created_at, updated_at) VALUES (?, ?, ?, ?, ?, 'codex', 'ordinary', 'operator', NULL, 'QkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkJCQkI', 'confirmed', 'active', ?, NULL, NULL, ?, ?)",
                            args: vec![
                                text(&restored_central_session_id),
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
                            sql: "DELETE FROM actor_machine_sessions WHERE machine_id = ? AND agent_session_id = ?",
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
pub(super) async fn verify_cp2_and_cp3_private_items_with_invited_thread_id() {
    let mut pair = CrossWorkspacePair::setup(6200).await;
    let org = pair.fixture.caller.organization_id().clone();
    let runtime = pair.fixture.host.central(&org).await.unwrap();

    // Create a real Project + WorkLogEntry in ws_a.
    let area_a = pair.fixture.area(6280).await;
    let m::ItemRef::Project(project_id) = created(
        call(
            &pair.fixture.host,
            &pair.fixture.caller,
            Some(pair.ws_a.clone()),
            6281,
            m::WorkspaceOperation::CreateProject {
                area_id: area_a,
                title: name("Private Project With Invited Thread"),
                lead: None,
                description: "Internal project".to_owned().try_into().unwrap(),
            },
        )
        .await,
    ) else {
        panic!("expected project");
    };
    let work_log_reply = call(
        &pair.fixture.host,
        &pair.fixture.caller,
        Some(pair.ws_a.clone()),
        6282,
        m::WorkspaceOperation::WorkLogAdd {
            project_id: project_id.clone(),
            body: "Internal work log".to_owned().try_into().unwrap(),
            category: m::WorkLogCategory::Log,
            supersedes: None,
            deliverable_id: None,
            tags: vec![],
        },
    )
    .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Created {
        item: m::ItemRef::WorkLogEntry(work_log_entry_id),
        position: work_log_pos,
    }) = work_log_reply.result
    else {
        panic!("expected work log created");
    };

    // Read the real work-log change_id and stamp thread_id = shared_thread on it to simulate
    // a WorkLogEntry carrying an invited thread_id through CP2's window firing path.
    let change_rows = runtime
        .runtime()
        .read_workspace(
            &pair.ws_a,
            Statement {
                sql: "SELECT change_id FROM workspace_changes WHERE position = ? AND item_kind = 'workLogEntry' AND item_id = ?",
                args: vec![
                    SqlValue::Integer(
                        i64::try_from(work_log_pos.get())
                            .unwrap()
                            .try_into()
                            .unwrap(),
                    ),
                    text(&work_log_entry_id),
                ],
            },
        )
        .await
        .unwrap();
    let SqlValue::Text(work_log_change_id) = &change_rows.rows[0][0] else {
        panic!("expected change_id");
    };
    assert!(matches!(
        runtime
            .runtime()
            .batch_workspace(
                &pair.ws_a,
                StatementBatch {
                    statements: vec![GuardedStatement {
                        statement: Statement {
                            sql: "UPDATE workspace_changes SET thread_id = ? WHERE change_id = ?",
                            args: vec![text(&pair.shared_thread), text(work_log_change_id)],
                        },
                        expect: RowExpectation::Exactly(1),
                    }],
                    alarm: AlarmUpdate::Unchanged,
                },
            )
            .await
            .unwrap(),
        BatchOutcome::Applied { .. }
    ));

    // Seed a 15m-aligned due window carrying that WorkLogEntry + invited shared_thread.
    let now_ts = pair.fixture.clock.utc_now();
    let due_ts =
        chrono::DateTime::from_timestamp((now_ts.timestamp().div_euclid(900) + 1) * 900, 0)
            .unwrap();
    let now_str = now_ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let due_str = due_ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let due_ms = SqlValue::Integer(due_ts.timestamp_millis().try_into().unwrap());
    let window_id: workspace_ids::NotificationWindowId = id(6283);
    let window_item_id: workspace_ids::NotificationWindowItemId = id(6284);
    let due_entry_id: WorkspaceId = id(6285);
    assert!(matches!(
        runtime
            .runtime()
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![
                    GuardedStatement {
                        statement: Statement {
                            sql: "INSERT INTO mail_notification_windows(window_id, recipient_actor, first_activity_at, due_at, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
                            args: vec![
                                text(&window_id),
                                text(&pair.actor_b),
                                text(&now_str),
                                text(&due_str),
                                text(&now_str),
                                text(&now_str),
                            ],
                        },
                        expect: RowExpectation::Exactly(1),
                    },
                    GuardedStatement {
                        statement: Statement {
                            sql: "INSERT INTO mail_notification_window_items(window_item_id, window_id, workspace_id, thread_id, change_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
                            args: vec![
                                text(&window_item_id),
                                text(&window_id),
                                text(&pair.ws_a),
                                text(&pair.shared_thread),
                                text(work_log_change_id),
                                text(&now_str),
                                text(&now_str),
                            ],
                        },
                        expect: RowExpectation::Exactly(1),
                    },
                    GuardedStatement {
                        statement: Statement {
                            sql: "INSERT INTO engine_due_entries(due_entry_id, work_kind, entry_role, subject_key, occurrence_ms, base_due_ms, effective_due_ms, created_at, updated_at) VALUES (?, 'notice_window', 'item', ?, ?, ?, ?, ?, ?)",
                            args: vec![
                                text(&due_entry_id),
                                text(&window_id),
                                due_ms.clone(),
                                due_ms.clone(),
                                due_ms,
                                text(&now_str),
                                text(&now_str),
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

    pair.fixture
        .clock
        .advance(Duration::from_secs(960))
        .await
        .unwrap();
    let _ = runtime.after_event().await.unwrap();
    let remaining_windows = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT COUNT(*) FROM mail_notification_windows WHERE recipient_actor = ?",
            args: vec![text(&pair.actor_b)],
        })
        .await
        .unwrap();
    assert_eq!(
        remaining_windows.rows,
        vec![vec![SqlValue::Integer(0.try_into().unwrap())]],
        "CP2 must fire & discard WorkLogEntry window carrying invited thread_id"
    );
    assert_eq!(
        pair.mail_count_for_b("notice").await,
        0,
        "CP2 must queue zero notices for WorkLogEntry carrying invited thread_id"
    );

    // CP3 mixed-batch notices: valid invited-thread Post + private WorkLogEntry/Project carrying
    // the SAME invited shared_thread must be blocked completely, while control Post-only notice is Ready!
    pair.refresh_callers().await;
    let now_after = pair.fixture.clock.utc_now();
    let created_str = now_after.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let window_end_str = (now_after + chrono::Duration::hours(24))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);

    let valid_post_item_for_control = build_notice_item(
        pair.ws_a.clone(),
        Some(pair.shared_thread.clone()),
        id::<ChangeId>(6290),
        m::ItemRef::Post(id::<PostId>(6291)),
        pair.actor_b.clone(),
        m::ChangeEvent::Posted,
    );
    let valid_post_item_for_wl = build_notice_item(
        pair.ws_a.clone(),
        Some(pair.shared_thread.clone()),
        id::<ChangeId>(6288),
        m::ItemRef::Post(id::<PostId>(6291)),
        pair.actor_b.clone(),
        m::ChangeEvent::Posted,
    );
    let valid_post_item_for_proj = build_notice_item(
        pair.ws_a.clone(),
        Some(pair.shared_thread.clone()),
        id::<ChangeId>(6289),
        m::ItemRef::Post(id::<PostId>(6291)),
        pair.actor_b.clone(),
        m::ChangeEvent::Posted,
    );
    let private_work_log_item = build_notice_item(
        pair.ws_a.clone(),
        Some(pair.shared_thread.clone()),
        id::<ChangeId>(6292),
        m::ItemRef::WorkLogEntry(work_log_entry_id),
        pair.actor_b.clone(),
        m::ChangeEvent::Created,
    );
    let private_project_item = build_notice_item(
        pair.ws_a.clone(),
        Some(pair.shared_thread.clone()),
        id::<ChangeId>(6293),
        m::ItemRef::Project(project_id),
        pair.actor_b.clone(),
        m::ChangeEvent::Created,
    );

    let control_id: MessageId = id(6294);
    let mixed_work_log_id: MessageId = id(6295);
    let mixed_project_id: MessageId = id(6296);

    assert!(matches!(
        runtime
            .runtime()
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![
                    insert_notice_statement(
                        &control_id,
                        &pair.sess_b,
                        &pair.actor_b,
                        &MessageBody::Notice {
                            items: vec![valid_post_item_for_control],
                        },
                        &created_str,
                        &window_end_str,
                    ),
                    insert_notice_statement(
                        &mixed_work_log_id,
                        &pair.sess_b,
                        &pair.actor_b,
                        &MessageBody::Notice {
                            items: vec![valid_post_item_for_wl, private_work_log_item],
                        },
                        &created_str,
                        &window_end_str,
                    ),
                    insert_notice_statement(
                        &mixed_project_id,
                        &pair.sess_b,
                        &pair.actor_b,
                        &MessageBody::Notice {
                            items: vec![valid_post_item_for_proj, private_project_item],
                        },
                        &created_str,
                        &window_end_str,
                    ),
                ],
                alarm: AlarmUpdate::Unchanged,
            })
            .await
            .unwrap(),
        BatchOutcome::Applied { .. }
    ));

    let attachment = pair.caller_b.connection().attachment();
    let WelcomeDeliveryPage::Ready(welcome_rows) = runtime
        .windowed_welcome_page(&attachment, None)
        .await
        .unwrap()
    else {
        panic!("expected Ready welcome page");
    };
    let welcome_ids: Vec<MessageId> = welcome_rows
        .into_iter()
        .map(|row| row.message.message_id)
        .collect();
    assert!(
        welcome_ids.contains(&control_id),
        "control Post-only notice must be offered"
    );
    assert!(
        !welcome_ids.contains(&mixed_work_log_id),
        "CP3 must block mixed batch containing WorkLogEntry with invited thread_id"
    );
    assert!(
        !welcome_ids.contains(&mixed_project_id),
        "CP3 must block mixed batch containing Project with invited thread_id"
    );
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &control_id)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ready(_)
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &mixed_work_log_id)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ineligible
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &mixed_project_id)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ineligible
    ));

    pair.close().await;
}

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

/// Finding 4 (Tokio): Malformed `active` collaboration rows (missing acceptance metadata) AND
/// unknown `state` strings fail with `StoreFailure::Corrupt` across CP1, CP3, and `ListSharedThreads`.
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

    // CP3 must fail with Corrupt on both welcome page and direct offer read.
    assert!(matches!(
        runtime.windowed_welcome_page(&attachment, None).await,
        Err(StoreFailure::Corrupt { .. })
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &direct_id)
            .await,
        Err(StoreFailure::Corrupt { .. })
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

    // Case B: Unknown `state` string ('bogus_state') must ALSO fail with Corrupt everywhere.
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
        Err(StoreFailure::Corrupt { .. })
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &direct_id)
            .await,
        Err(StoreFailure::Corrupt { .. })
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
