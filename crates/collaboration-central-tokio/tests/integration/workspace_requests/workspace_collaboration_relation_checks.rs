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
        Ok(WelcomeDeliveryPage::Ready(offers)) if offers.is_empty()
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &notice_id)
            .await,
        Ok(WindowedDeliveryDecision::Ineligible)
    ));

    pair.post_shared_thread_for_b(8184, "Post blocked by mismatched invitation collab_id")
        .await;
    // The corrupt invitation costs this recipient its notice, not the workspace its place.
    runtime.drain_workspace(&pair.ws_a).await.unwrap();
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

    let actor_b_id = pair.actor_b.clone();
    let shared_thread_id = pair.shared_thread.clone();
    let seed_window = |seed: u32, now_ts: chrono::DateTime<chrono::Utc>, ch_a: &str, ch_b: &str| {
        let due_ts =
            chrono::DateTime::from_timestamp((now_ts.timestamp().div_euclid(600) + 1) * 600, 0)
                .unwrap();
        let now_str = now_ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let due_str = due_ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
        let due_ms = SqlValue::Integer(due_ts.timestamp_millis().try_into().unwrap());
        let window_id: workspace_ids::NotificationWindowId = id(seed);
        let item_a: workspace_ids::NotificationWindowItemId = id(seed + 1);
        let item_b: workspace_ids::NotificationWindowItemId = id(seed + 2);
        let due_entry_id: WorkspaceId = id(seed + 3);
        StatementBatch {
            statements: vec![
                GuardedStatement {
                    statement: Statement {
                        sql: "INSERT INTO mail_notification_windows(window_id, recipient_actor, first_activity_at, due_at, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
                        args: vec![
                            text(&window_id),
                            text(&actor_b_id),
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
                            text(&item_a),
                            text(&window_id),
                            text(&ws_a_id),
                            text(&shared_thread_id),
                            text(ch_a),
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
                            text(&item_b),
                            text(&window_id),
                            text(&ws_a_id),
                            text(&shared_thread_id),
                            text(ch_b),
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
        }
    };

    // Seed a 10m-aligned due window for actor_b holding BOTH the shared-thread Link and Reference.
    let add_window = seed_window(
        8282,
        pair.fixture.clock.utc_now(),
        &link_change_id,
        &ref_change_id,
    );
    assert!(matches!(
        runtime
            .runtime()
            .statement_host()
            .run_batch(add_window)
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

    // Delete BOTH shared-thread Link and Reference:
    // (1) Already-queued AddLink/AddReference notice must STILL pass CP3 after deletion.
    // (2) RemoveLink/RemoveReference notices must pass BOTH CP2 and CP3 with decoded Removed items.
    let rm_link_reply = call(
        &pair.fixture.host,
        &pair.caller_a,
        Some(pair.ws_a.clone()),
        8300,
        m::WorkspaceOperation::RemoveLink {
            link_id: link_id.clone(),
        },
    )
    .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Removed {
        position: rm_link_pos,
        ..
    }) = rm_link_reply.result
    else {
        panic!("expected Link removed, got {:?}", rm_link_reply.result);
    };
    let rm_ref_reply = call(
        &pair.fixture.host,
        &pair.caller_a,
        Some(pair.ws_a.clone()),
        8301,
        m::WorkspaceOperation::RemoveReference {
            reference_id: reference_id.clone(),
        },
    )
    .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Removed {
        position: rm_ref_pos,
        ..
    }) = rm_ref_reply.result
    else {
        panic!("expected Reference removed, got {:?}", rm_ref_reply.result);
    };

    // Post-enqueue deletion: queued AddLink/AddReference notice still passes CP3!
    let WelcomeDeliveryPage::Ready(post_del_rows) = runtime
        .windowed_welcome_page(&attachment, None)
        .await
        .unwrap()
    else {
        panic!("expected Ready welcome page after relation deletion");
    };
    assert!(
        post_del_rows
            .iter()
            .any(|row| row.message.message_id == notice_id),
        "queued AddLink/AddReference notice must remain deliverable at CP3 after deletion"
    );
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &notice_id)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ready(_)
    ));

    // RemoveLink/RemoveReference notices pass CP2 & CP3!
    let (rm_link_change_id, rm_link_thread) =
        read_change(rm_link_pos, "link", link_id.to_string()).await;
    assert_eq!(rm_link_thread, text(&pair.shared_thread));
    let (rm_ref_change_id, rm_ref_thread) =
        read_change(rm_ref_pos, "reference", reference_id.to_string()).await;
    assert_eq!(rm_ref_thread, text(&pair.shared_thread));
    let rm_window = seed_window(
        8302,
        pair.fixture.clock.utc_now(),
        &rm_link_change_id,
        &rm_ref_change_id,
    );
    assert!(matches!(
        runtime
            .runtime()
            .statement_host()
            .run_batch(rm_window)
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
    assert_eq!(
        pair.mail_count_for_b("notice").await,
        2,
        "CP2 must deliver RemoveLink/RemoveReference notice on an invited shared thread"
    );
    let rm_notice_id = pair.latest_notice_id_for_b().await;
    assert_ne!(rm_notice_id, notice_id);
    let rm_body_rows = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT body FROM mail_messages WHERE message_id = ?",
            args: vec![text(&rm_notice_id)],
        })
        .await
        .unwrap();
    let SqlValue::Text(rm_body_json) = &rm_body_rows.rows[0][0] else {
        panic!("expected removed notice body text");
    };
    let MessageBody::Notice { items: rm_items } =
        serde_json::from_str::<MessageBody>(rm_body_json).unwrap()
    else {
        panic!("expected Notice body for removed relations");
    };
    assert!(
        rm_items.iter().any(|item| {
            item.item == m::ItemRef::Link(link_id.clone()) && item.event == m::ChangeEvent::Removed
        }),
        "removed notice payload must contain removed ItemRef::Link({link_id}), got {rm_items:?}"
    );
    assert!(
        rm_items.iter().any(|item| {
            item.item == m::ItemRef::Reference(reference_id.clone())
                && item.event == m::ChangeEvent::Removed
        }),
        "removed notice payload must contain removed ItemRef::Reference({reference_id}), got {rm_items:?}"
    );
    pair.refresh_callers().await;
    let attachment = pair.caller_b.connection().attachment();
    let WelcomeDeliveryPage::Ready(rm_welcome_rows) = runtime
        .windowed_welcome_page(&attachment, None)
        .await
        .unwrap()
    else {
        panic!("expected Ready welcome page for removed relation notice");
    };
    assert!(
        rm_welcome_rows
            .iter()
            .any(|row| row.message.message_id == rm_notice_id),
        "CP3 welcome page must include RemoveLink/RemoveReference notice"
    );
    assert!(matches!(
        runtime
            .prepare_windowed_delivery(&attachment, &rm_notice_id)
            .await
            .unwrap(),
        WindowedDeliveryDecision::Ready(_)
    ));

    private_relation_notices::verify_private_relations(
        &mut pair,
        notice_id,
        rm_notice_id,
        read_change,
        seed_window,
    )
    .await;
    pair.close().await;
}

#[path = "private_notices/private_relation_notices.rs"]
mod private_relation_notices;
