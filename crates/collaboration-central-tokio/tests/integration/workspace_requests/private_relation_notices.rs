use super::*;

pub(super) async fn verify_private_relations<
    ChangeRead: std::future::Future<Output = (String, SqlValue)>,
>(
    pair: &mut CrossWorkspacePair,
    notice_id: MessageId,
    rm_notice_id: MessageId,
    read_change: impl Fn(m::ChangePosition, &'static str, String) -> ChangeRead,
    seed_window: impl Fn(u32, chrono::DateTime<chrono::Utc>, &str, &str) -> StatementBatch,
) {
    let org = pair.fixture.caller.organization_id().clone();
    let runtime = pair.fixture.host.central(&org).await.unwrap();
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
            source: m::ReferenceSource::WorkLogEntry(work_log_id.clone()),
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

    let priv_window = seed_window(
        8291,
        pair.fixture.clock.utc_now(),
        &priv_link_change_id,
        &priv_ref_change_id,
    );
    assert!(matches!(
        runtime
            .runtime()
            .statement_host()
            .run_batch(priv_window)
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
        2,
        "CP2 must queue zero new notices for private WorkLogEntry-parented Link/Reference"
    );

    // Deleted private WorkLogEntry-parented Link/Reference (created row has thread_id = NULL,
    // live row deleted) must STILL be blocked at BOTH CP2 and CP3 even if a notice carries shared_thread!
    pair.refresh_callers().await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Created {
        item: m::ItemRef::Link(del_priv_link_id),
        ..
    }) = call(
        &pair.fixture.host,
        &pair.caller_a,
        Some(pair.ws_a.clone()),
        8310,
        m::WorkspaceOperation::AddLink {
            source: m::ReferenceSource::WorkLogEntry(work_log_id.clone()),
            url: "https://example.invalid/deleted-private-link".to_owned(),
            title: "Deleted private link".to_owned(),
            details: None,
        },
    )
    .await
    .result
    else {
        panic!("expected deleted private link created");
    };
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Created {
        item: m::ItemRef::Reference(del_priv_ref_id),
        ..
    }) = call(
        &pair.fixture.host,
        &pair.caller_a,
        Some(pair.ws_a.clone()),
        8311,
        m::WorkspaceOperation::AddReference {
            source: m::ReferenceSource::WorkLogEntry(work_log_id),
            target: m::ReferenceTarget::try_from(m::ItemRef::Thread(pair.shared_thread.clone()))
                .unwrap(),
            details: None,
        },
    )
    .await
    .result
    else {
        panic!("expected deleted private ref created");
    };
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Removed {
        position: del_priv_link_rm_pos,
        ..
    }) = call(
        &pair.fixture.host,
        &pair.caller_a,
        Some(pair.ws_a.clone()),
        8312,
        m::WorkspaceOperation::RemoveLink {
            link_id: del_priv_link_id.clone(),
        },
    )
    .await
    .result
    else {
        panic!("expected deleted private link removed");
    };
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Removed {
        position: del_priv_ref_rm_pos,
        ..
    }) = call(
        &pair.fixture.host,
        &pair.caller_a,
        Some(pair.ws_a.clone()),
        8313,
        m::WorkspaceOperation::RemoveReference {
            reference_id: del_priv_ref_id.clone(),
        },
    )
    .await
    .result
    else {
        panic!("expected deleted private ref removed");
    };
    let (del_priv_link_rm_ch, _) =
        read_change(del_priv_link_rm_pos, "link", del_priv_link_id.to_string()).await;
    let (del_priv_ref_rm_ch, _) = read_change(
        del_priv_ref_rm_pos,
        "reference",
        del_priv_ref_id.to_string(),
    )
    .await;
    // Stamp invited shared_thread on the removed rows (created rows remain thread_id = NULL).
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
                                args: vec![text(&pair.shared_thread), text(&del_priv_link_rm_ch)],
                            },
                            expect: RowExpectation::Exactly(1),
                        },
                        GuardedStatement {
                            statement: Statement {
                                sql: "UPDATE workspace_changes SET thread_id = ? WHERE change_id = ?",
                                args: vec![text(&pair.shared_thread), text(&del_priv_ref_rm_ch)],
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
    let del_priv_window = seed_window(
        8314,
        pair.fixture.clock.utc_now(),
        &del_priv_link_rm_ch,
        &del_priv_ref_rm_ch,
    );
    assert!(matches!(
        runtime
            .runtime()
            .statement_host()
            .run_batch(del_priv_window)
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
        "CP2 must still block deleted private WorkLogEntry Link/Reference carrying invited thread_id"
    );

    // CP3 negative: direct queued Notice rows carrying live OR deleted private WorkLogEntry
    // Links/References with the invited shared_thread must be blocked on both welcome page and prepare!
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
    let del_priv_link_msg_id: MessageId = id(8320);
    let del_priv_ref_msg_id: MessageId = id(8321);
    let make_notice_stmt = |msg_id: &MessageId,
                            ch_id: ChangeId,
                            item: m::ItemRef,
                            event: m::ChangeEvent| {
        let body_json = serde_json::to_string(&MessageBody::Notice {
            items: vec![NoticeItem {
                workspace_id: pair.ws_a.clone(),
                thread_id: Some(pair.shared_thread.clone()),
                change_id: ch_id.clone(),
                position: m::ChangePosition::try_from(1_u64).unwrap(),
                item,
                actor: pair.actor_b.clone(),
                event,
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
                        m::ChangeEvent::Created,
                    ),
                    make_notice_stmt(
                        &priv_ref_msg_id,
                        id::<ChangeId>(8298),
                        m::ItemRef::Reference(priv_ref_id),
                        m::ChangeEvent::Created,
                    ),
                    make_notice_stmt(
                        &del_priv_link_msg_id,
                        id::<ChangeId>(8322),
                        m::ItemRef::Link(del_priv_link_id),
                        m::ChangeEvent::Removed,
                    ),
                    make_notice_stmt(
                        &del_priv_ref_msg_id,
                        id::<ChangeId>(8323),
                        m::ItemRef::Reference(del_priv_ref_id),
                        m::ChangeEvent::Removed,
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
    assert!(welcome_ids.contains(&rm_notice_id));
    for blocked in [
        &priv_link_msg_id,
        &priv_ref_msg_id,
        &del_priv_link_msg_id,
        &del_priv_ref_msg_id,
    ] {
        assert!(
            !welcome_ids.contains(blocked),
            "CP3 welcome page must block private (live or deleted) WorkLogEntry relation {blocked}"
        );
        assert!(matches!(
            runtime
                .prepare_windowed_delivery(&attachment, blocked)
                .await
                .unwrap(),
            WindowedDeliveryDecision::Ineligible
        ));
    }
}
