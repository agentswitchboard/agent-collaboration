use super::*;
pub(in super::super) async fn verify_cp2_and_cp3_private_items_with_invited_thread_id() {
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

    // Seed a 10m-aligned due window carrying that WorkLogEntry + invited shared_thread.
    let now_ts = pair.fixture.clock.utc_now();
    let due_ts =
        chrono::DateTime::from_timestamp((now_ts.timestamp().div_euclid(600) + 1) * 600, 0)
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
