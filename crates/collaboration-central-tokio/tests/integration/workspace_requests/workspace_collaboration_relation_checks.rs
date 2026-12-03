//! Dual-host V1 regression helpers (Tokio):
//! 1) Invitation `collaboration_id` mismatch (A-B invitation pointing to A-C) rejected at CP2, CP3, and discovery.
//! 2) Shared-thread `Link` & `Reference` notices admitted at CP2 and CP3 (with decoded payload check),
//!    while private `WorkLogEntry`-parented `Link` & `Reference` notices carrying an invited `thread_id`
//!    are strictly blocked at BOTH CP2 and CP3.
use super::support::*;
use super::workspace_collaboration::{create_named_workspace, person_caller};
use super::workspace_collaboration_checkpoints::CrossWorkspacePair;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use fleet_contracts::mail_link::{WelcomeDeliveryPage, WindowedDeliveryDecision};
use router_clock::RuntimeClock;
use std::time::Duration;
use workspace_ids::{ChangeId, MessageId, WorkspaceId};
use workspace_model as m;
use workspace_model::central_mail::{MessageBody, MessageSender, NoticeItem};
use workspace_model::workspace_collaboration_wire::{
    CollaborationPageLimit, WorkspaceCollaborationAnswer, WorkspaceCollaborationCommand,
    WorkspaceCollaborationOperation, WorkspaceCollaborationResult,
};

pub(super) async fn verify_mismatched_invitation_collaboration_id_rejected_by_cp2_and_cp3() {
    let mut pair = CrossWorkspacePair::setup(8100).await;
    let org = pair.fixture.caller.organization_id().clone();
    let runtime = pair.fixture.host.central(&org).await.unwrap();
    let owner = person_caller(signed::OWNER);

    // Create workspace C and an Active A<->C collaboration so its ID passes SQLite FK checks.
    let ws_c =
        create_named_workspace(&pair.fixture.host, &pair.fixture.caller, 8180, "Peer C").await;
    let WorkspaceCollaborationResult::Done {
        answer: WorkspaceCollaborationAnswer::Proposed {
            collaboration: ac, ..
        },
    } = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Propose {
                request_id: id(8181),
                proposing_workspace_id: pair.ws_a.clone(),
                peer_workspace_id: ws_c.clone(),
            },
        })
        .await
        .unwrap()
    else {
        panic!("expected A-C proposal");
    };
    let collab_ac = ac.collaboration_id().clone();
    assert!(matches!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Accept {
                    request_id: id(8182),
                    collaboration_id: collab_ac.clone(),
                    accepting_workspace_id: ws_c,
                },
            })
            .await
            .unwrap(),
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Accepted { .. }
        }
    ));

    pair.post_shared_thread_for_b(8183, "Healthy shared notice before collab-id mismatch")
        .await;
    pair.fixture
        .clock
        .advance(Duration::from_secs(960))
        .await
        .unwrap();
    let _ = runtime.after_event().await.unwrap();
    let notice_id = pair.latest_notice_id_for_b().await;
    pair.refresh_callers().await;
    let attachment = pair.caller_b.connection().attachment();
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &notice_id)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ready(_)
    ));

    // Point (ws_a, shared_thread, ws_b)'s invitation row at A<->C's collaboration_id while A<->B remains Active.
    assert!(matches!(
        runtime
            .runtime()
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![GuardedStatement {
                    statement: Statement {
                        sql: "UPDATE workspace_shared_threads SET collaboration_id = ? WHERE host_workspace_id = ? AND thread_id = ? AND invited_workspace_id = ?",
                        args: vec![
                            text(&collab_ac),
                            text(&pair.ws_a),
                            text(&pair.shared_thread),
                            text(&pair.ws_b),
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
        Err(StoreFailure::Corrupt { .. })
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &notice_id)
            .await,
        Err(StoreFailure::Corrupt { .. })
    ));

    pair.post_shared_thread_for_b(8184, "Post blocked by mismatched invitation collab_id")
        .await;
    assert!(matches!(
        runtime.drain_workspace(&pair.ws_a).await,
        Err(StoreFailure::Corrupt { .. })
    ));
    let windows = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT COUNT(*) FROM mail_notification_windows WHERE recipient_actor = ?",
            args: vec![text(&pair.actor_b)],
        })
        .await
        .unwrap();
    assert_eq!(
        windows.rows,
        vec![vec![SqlValue::Integer(0.try_into().unwrap())]]
    );
    assert_eq!(pair.mail_count_for_b("notice").await, 1);

    assert!(matches!(
        runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner,
                operation: WorkspaceCollaborationOperation::ListSharedThreads {
                    workspace_id: pair.ws_b.clone(),
                    peer_workspace_id: None,
                    limit: CollaborationPageLimit::default(),
                    after: None,
                },
            })
            .await,
        Err(StoreFailure::Corrupt { .. })
    ));

    pair.close().await;
}

pub(super) async fn verify_shared_thread_link_and_reference_notices_admitted_and_private_blocked() {
    let mut pair = CrossWorkspacePair::setup(8200).await;
    let org = pair.fixture.caller.organization_id().clone();
    let runtime = pair.fixture.host.central(&org).await.unwrap();

    // Positive: real Link and Reference attached to the invited shared_thread in ws_a.
    let link_reply = call(
        &pair.fixture.host,
        &pair.fixture.caller,
        Some(pair.ws_a.clone()),
        8280,
        m::WorkspaceOperation::AddLink {
            source: m::ReferenceSource::Thread(pair.shared_thread.clone()),
            url: "https://example.invalid/shared-doc".to_owned(),
            title: "Shared thread link".to_owned(),
            details: None,
        },
    )
    .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Created {
        item: m::ItemRef::Link(link_id),
        position: link_pos,
    }) = link_reply.result
    else {
        panic!("expected Link created, got {:?}", link_reply.result);
    };

    let ref_reply = call(
        &pair.fixture.host,
        &pair.fixture.caller,
        Some(pair.ws_a.clone()),
        8281,
        m::WorkspaceOperation::AddReference {
            source: m::ReferenceSource::Thread(pair.shared_thread.clone()),
            target: m::ReferenceTarget::try_from(m::ItemRef::Thread(pair.shared_thread.clone()))
                .unwrap(),
            details: None,
        },
    )
    .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Created {
        item: m::ItemRef::Reference(reference_id),
        position: ref_pos,
    }) = ref_reply.result
    else {
        panic!("expected Reference created, got {:?}", ref_reply.result);
    };

    let ws_a_id = pair.ws_a.clone();
    let read_change = |pos: m::ChangePosition, kind: &'static str, item_id: String| {
        let runtime = runtime.clone();
        let ws_a = ws_a_id.clone();
        async move {
            let rows = runtime
                .runtime()
                .read_workspace(
                    &ws_a,
                    Statement {
                        sql: "SELECT change_id, thread_id FROM workspace_changes WHERE position = ? AND item_kind = ? AND item_id = ?",
                        args: vec![
                            SqlValue::Integer(
                                i64::try_from(pos.get()).unwrap().try_into().unwrap(),
                            ),
                            text(kind),
                            text(&item_id),
                        ],
                    },
                )
                .await
                .unwrap();
            let SqlValue::Text(change_id) = &rows.rows[0][0] else {
                panic!("expected change_id");
            };
            (change_id.clone(), rows.rows[0][1].clone())
        }
    };
    let (link_change_id, link_thread_col) =
        read_change(link_pos, "link", link_id.to_string()).await;
    assert_eq!(link_thread_col, text(&pair.shared_thread));
    let (ref_change_id, ref_thread_col) =
        read_change(ref_pos, "reference", reference_id.to_string()).await;
    assert_eq!(ref_thread_col, text(&pair.shared_thread));

    // Seed a 15m-aligned due window for actor_b holding BOTH the shared-thread Link and Reference.
    let now_ts = pair.fixture.clock.utc_now();
    let due_ts =
        chrono::DateTime::from_timestamp((now_ts.timestamp().div_euclid(900) + 1) * 900, 0)
            .unwrap();
    let now_str = now_ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let due_str = due_ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let due_ms = SqlValue::Integer(due_ts.timestamp_millis().try_into().unwrap());
    let window_id: workspace_ids::NotificationWindowId = id(8282);
    let item_link_id: workspace_ids::NotificationWindowItemId = id(8283);
    let item_ref_id: workspace_ids::NotificationWindowItemId = id(8284);
    let due_entry_id: WorkspaceId = id(8285);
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
                                text(&item_link_id),
                                text(&window_id),
                                text(&pair.ws_a),
                                text(&pair.shared_thread),
                                text(&link_change_id),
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
                                text(&item_ref_id),
                                text(&window_id),
                                text(&pair.ws_a),
                                text(&pair.shared_thread),
                                text(&ref_change_id),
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
    assert_eq!(pair.mail_count_for_b("notice").await, 1);
    let notice_id = pair.latest_notice_id_for_b().await;

    // Decode mail_messages.body and assert BOTH ItemRef::Link and ItemRef::Reference are present!
    let body_rows = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT body FROM mail_messages WHERE message_id = ?",
            args: vec![text(&notice_id)],
        })
        .await
        .unwrap();
    let SqlValue::Text(body_json) = &body_rows.rows[0][0] else {
        panic!("expected notice body text");
    };
    let MessageBody::Notice { items } = serde_json::from_str::<MessageBody>(body_json).unwrap()
    else {
        panic!("expected Notice body");
    };
    assert!(
        items
            .iter()
            .any(|item| item.item == m::ItemRef::Link(link_id.clone())),
        "delivered notice payload must contain ItemRef::Link({link_id}), got {items:?}"
    );
    assert!(
        items
            .iter()
            .any(|item| item.item == m::ItemRef::Reference(reference_id.clone())),
        "delivered notice payload must contain ItemRef::Reference({reference_id}), got {items:?}"
    );

    pair.refresh_callers().await;
    let attachment = pair.caller_b.connection().attachment();
    let WelcomeDeliveryPage::Ready(rows) = runtime
        .windowed_welcome_page(&attachment, None)
        .await
        .unwrap()
    else {
        panic!("expected Ready welcome page");
    };
    assert!(rows.iter().any(|row| row.message.message_id == notice_id));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &notice_id)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ready(_)
    ));

    // Negative: create a private Project + WorkLogEntry in ws_a and attach a real Link and
    // Reference to that private WorkLogEntry. Even if a notice carries the INVITED shared_thread,
    // BOTH CP2 and CP3 must verify the owning workspace store parent and BLOCK it!
    let m::ItemRef::Area(area_a) = created(
        call(
            &pair.fixture.host,
            &pair.caller_a,
            Some(pair.ws_a.clone()),
            8286,
            m::WorkspaceOperation::CreateArea {
                name: name("Private Area For Link Ref"),
                description: "Internal area".to_owned().try_into().unwrap(),
            },
        )
        .await,
    ) else {
        panic!("expected area");
    };
    let m::ItemRef::Project(project_id) = created(
        call(
            &pair.fixture.host,
            &pair.caller_a,
            Some(pair.ws_a.clone()),
            8287,
            m::WorkspaceOperation::CreateProject {
                area_id: area_a,
                title: name("Private Project For Link Ref"),
                lead: None,
                description: "Internal project".to_owned().try_into().unwrap(),
            },
        )
        .await,
    ) else {
        panic!("expected project");
    };
    let m::ItemRef::WorkLogEntry(work_log_id) = created(
        call(
            &pair.fixture.host,
            &pair.caller_a,
            Some(pair.ws_a.clone()),
            8288,
            m::WorkspaceOperation::WorkLogAdd {
                project_id,
                body: "Private work log".to_owned().try_into().unwrap(),
                category: m::WorkLogCategory::Log,
                supersedes: None,
                deliverable_id: None,
                tags: vec![],
            },
        )
        .await,
    ) else {
        panic!("expected work log entry");
    };

    let priv_link_reply = call(
        &pair.fixture.host,
        &pair.caller_a,
        Some(pair.ws_a.clone()),
        8289,
        m::WorkspaceOperation::AddLink {
            source: m::ReferenceSource::WorkLogEntry(work_log_id.clone()),
            url: "https://example.invalid/private-log-doc".to_owned(),
            title: "Private work log link".to_owned(),
            details: None,
        },
    )
    .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Created {
        item: m::ItemRef::Link(priv_link_id),
        position: priv_link_pos,
    }) = priv_link_reply.result
    else {
        panic!("expected private link created");
    };

    let priv_ref_reply = call(
        &pair.fixture.host,
        &pair.caller_a,
        Some(pair.ws_a.clone()),
        8290,
        m::WorkspaceOperation::AddReference {
            source: m::ReferenceSource::WorkLogEntry(work_log_id),
            target: m::ReferenceTarget::try_from(m::ItemRef::Thread(pair.shared_thread.clone()))
                .unwrap(),
            details: None,
        },
    )
    .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Created {
        item: m::ItemRef::Reference(priv_ref_id),
        position: priv_ref_pos,
    }) = priv_ref_reply.result
    else {
        panic!("expected private reference created");
    };

    let (priv_link_change_id, _) =
        read_change(priv_link_pos, "link", priv_link_id.to_string()).await;
    let (priv_ref_change_id, _) =
        read_change(priv_ref_pos, "reference", priv_ref_id.to_string()).await;

    // Stamp the invited shared_thread onto both private workspace_changes rows and fire a due
    // CP2 window carrying them: CP2 must verify the owning workspace parent and queue ZERO notices!
    assert!(matches!(
        runtime
            .runtime()
            .batch_workspace(
                &pair.ws_a,
                StatementBatch {
                    statements: vec![
                        GuardedStatement {
                            statement: Statement {
                                sql: "UPDATE workspace_changes SET thread_id = ? WHERE change_id = ?",
                                args: vec![text(&pair.shared_thread), text(&priv_link_change_id)],
                            },
                            expect: RowExpectation::Exactly(1),
                        },
                        GuardedStatement {
                            statement: Statement {
                                sql: "UPDATE workspace_changes SET thread_id = ? WHERE change_id = ?",
                                args: vec![text(&pair.shared_thread), text(&priv_ref_change_id)],
                            },
                            expect: RowExpectation::Exactly(1),
                        },
                    ],
                    alarm: AlarmUpdate::Unchanged,
                },
            )
            .await
            .unwrap(),
        BatchOutcome::Applied { .. }
    ));

    let now_ts2 = pair.fixture.clock.utc_now();
    let due_ts2 =
        chrono::DateTime::from_timestamp((now_ts2.timestamp().div_euclid(900) + 1) * 900, 0)
            .unwrap();
    let now_str2 = now_ts2.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let due_str2 = due_ts2.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let due_ms2 = SqlValue::Integer(due_ts2.timestamp_millis().try_into().unwrap());
    let priv_window_id: workspace_ids::NotificationWindowId = id(8291);
    let priv_item_link_id: workspace_ids::NotificationWindowItemId = id(8292);
    let priv_item_ref_id: workspace_ids::NotificationWindowItemId = id(8293);
    let priv_due_entry_id: WorkspaceId = id(8294);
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
                                text(&priv_window_id),
                                text(&pair.actor_b),
                                text(&now_str2),
                                text(&due_str2),
                                text(&now_str2),
                                text(&now_str2),
                            ],
                        },
                        expect: RowExpectation::Exactly(1),
                    },
                    GuardedStatement {
                        statement: Statement {
                            sql: "INSERT INTO mail_notification_window_items(window_item_id, window_id, workspace_id, thread_id, change_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
                            args: vec![
                                text(&priv_item_link_id),
                                text(&priv_window_id),
                                text(&pair.ws_a),
                                text(&pair.shared_thread),
                                text(&priv_link_change_id),
                                text(&now_str2),
                                text(&now_str2),
                            ],
                        },
                        expect: RowExpectation::Exactly(1),
                    },
                    GuardedStatement {
                        statement: Statement {
                            sql: "INSERT INTO mail_notification_window_items(window_item_id, window_id, workspace_id, thread_id, change_id, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
                            args: vec![
                                text(&priv_item_ref_id),
                                text(&priv_window_id),
                                text(&pair.ws_a),
                                text(&pair.shared_thread),
                                text(&priv_ref_change_id),
                                text(&now_str2),
                                text(&now_str2),
                            ],
                        },
                        expect: RowExpectation::Exactly(1),
                    },
                    GuardedStatement {
                        statement: Statement {
                            sql: "INSERT INTO engine_due_entries(due_entry_id, work_kind, entry_role, subject_key, occurrence_ms, base_due_ms, effective_due_ms, created_at, updated_at) VALUES (?, 'notice_window', 'item', ?, ?, ?, ?, ?, ?)",
                            args: vec![
                                text(&priv_due_entry_id),
                                text(&priv_window_id),
                                due_ms2.clone(),
                                due_ms2.clone(),
                                due_ms2,
                                text(&now_str2),
                                text(&now_str2),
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
        "CP2 must fire & discard private Link/Reference window carrying invited thread_id"
    );
    assert_eq!(
        pair.mail_count_for_b("notice").await,
        1,
        "CP2 must queue zero new notices for private WorkLogEntry-parented Link/Reference"
    );

    // CP3 negative: direct queued Notice rows carrying the private Link or private Reference with
    // the invited shared_thread must be blocked on both welcome page and prepare_windowed_delivery!
    pair.refresh_callers().await;
    let attachment = pair.caller_b.connection().attachment();
    let now_after = pair.fixture.clock.utc_now();
    let created_str = now_after.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let window_end_str = (now_after + chrono::Duration::hours(24))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let sender_json = serde_json::to_string(&MessageSender::Central).unwrap();
    let target_json = serde_json::to_string(&pair.sess_b).unwrap();

    let priv_link_msg_id: MessageId = id(8295);
    let priv_ref_msg_id: MessageId = id(8296);
    let make_notice_stmt = |msg_id: &MessageId, ch_id: ChangeId, item: m::ItemRef| {
        let body_json = serde_json::to_string(&MessageBody::Notice {
            items: vec![NoticeItem {
                workspace_id: pair.ws_a.clone(),
                thread_id: Some(pair.shared_thread.clone()),
                change_id: ch_id.clone(),
                position: m::ChangePosition::try_from(1_u64).unwrap(),
                item,
                actor: pair.actor_b.clone(),
                event: m::ChangeEvent::Created,
            }],
        })
        .unwrap();
        GuardedStatement {
            statement: Statement {
                sql: "INSERT INTO mail_messages(message_id,sender,target_machine_id,target_session,message_kind,body,state,source_change_id,recipient_actor,source_workspace_id,source_thread_id,created_at,updated_at,delivery_window_ends_at) VALUES (?,?,?,?,'notice',?,'queued',?,?,?,?,?,?,?)",
                args: vec![
                    text(msg_id),
                    text(&sender_json),
                    text(&pair.sess_b.machine_id),
                    text(&target_json),
                    text(&body_json),
                    text(&ch_id),
                    text(&pair.actor_b),
                    text(&pair.ws_a),
                    text(&pair.shared_thread),
                    text(&created_str),
                    text(&created_str),
                    text(&window_end_str),
                ],
            },
            expect: RowExpectation::Exactly(1),
        }
    };
    assert!(matches!(
        runtime
            .runtime()
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![
                    make_notice_stmt(
                        &priv_link_msg_id,
                        id::<ChangeId>(8297),
                        m::ItemRef::Link(priv_link_id),
                    ),
                    make_notice_stmt(
                        &priv_ref_msg_id,
                        id::<ChangeId>(8298),
                        m::ItemRef::Reference(priv_ref_id),
                    ),
                ],
                alarm: AlarmUpdate::Unchanged,
            })
            .await
            .unwrap(),
        BatchOutcome::Applied { .. }
    ));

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
    assert!(welcome_ids.contains(&notice_id));
    assert!(
        !welcome_ids.contains(&priv_link_msg_id),
        "CP3 welcome page must block private WorkLogEntry-parented Link carrying invited thread_id"
    );
    assert!(
        !welcome_ids.contains(&priv_ref_msg_id),
        "CP3 welcome page must block private WorkLogEntry-parented Reference carrying invited thread_id"
    );
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &priv_link_msg_id)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ineligible
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &priv_ref_msg_id)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ineligible
    ));

    pair.close().await;
}
