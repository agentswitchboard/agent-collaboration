use super::*;
pub(in super::super) async fn verify_cp2_and_cp3_private_items_with_invited_thread_id() {
    let mut pair = CrossWorkspacePair::setup(7200).await;
    let org = pair.fixture.caller.organization_id.clone();
    let runtime = pair.fixture.host.central(&org).await;

    let area_a = pair.fixture.area(7280).await;
    let m::ItemRef::Project(project_id) = created(
        call(
            &pair.fixture.host,
            &pair.fixture.caller,
            Some(pair.ws_a.clone()),
            7281,
            m::WorkspaceOperation::CreateProject {
                area_id: area_a,
                title: name("Workerd Private Project With Invited Thread"),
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
        7282,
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

    let change_rows = runtime
        .inspect_workspace(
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
            .workspace_batch(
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

    let now_ts =
        chrono::DateTime::from_timestamp_millis(pair.fixture.clock.0.load(Ordering::SeqCst))
            .unwrap();
    let due_ts =
        chrono::DateTime::from_timestamp((now_ts.timestamp().div_euclid(600) + 1) * 600, 0)
            .unwrap();
    let now_str = now_ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let due_str = due_ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let due_ms = SqlValue::Integer(due_ts.timestamp_millis().try_into().unwrap());
    let window_id: workspace_ids::NotificationWindowId = id(7283);
    let window_item_id: workspace_ids::NotificationWindowItemId = id(7284);
    let due_entry_id: WorkspaceId = id(7285);
    assert!(matches!(
        runtime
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

    pair.fixture.clock.0.fetch_add(960_000, Ordering::SeqCst);
    let _ = runtime.after_event().await.unwrap();
    let remaining_windows = runtime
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
        "Workerd CP2 must fire & discard WorkLogEntry window carrying invited thread_id"
    );
    assert_eq!(pair.mail_count_for_b("notice").await, 0);

    // CP3 mixed-batch notices on Workerd.
    pair.refresh_callers();
    let now_after =
        chrono::DateTime::from_timestamp_millis(pair.fixture.clock.0.load(Ordering::SeqCst))
            .unwrap();
    let created_str = now_after.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let window_end_str = (now_after + chrono::Duration::hours(24))
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true);

    let valid_post_item_for_control = build_notice_item(
        pair.ws_a.clone(),
        Some(pair.shared_thread.clone()),
        id::<ChangeId>(7290),
        m::ItemRef::Post(id::<PostId>(7291)),
        pair.actor_b.clone(),
        m::ChangeEvent::Posted,
    );
    let valid_post_item_for_wl = build_notice_item(
        pair.ws_a.clone(),
        Some(pair.shared_thread.clone()),
        id::<ChangeId>(7288),
        m::ItemRef::Post(id::<PostId>(7291)),
        pair.actor_b.clone(),
        m::ChangeEvent::Posted,
    );
    let valid_post_item_for_proj = build_notice_item(
        pair.ws_a.clone(),
        Some(pair.shared_thread.clone()),
        id::<ChangeId>(7289),
        m::ItemRef::Post(id::<PostId>(7291)),
        pair.actor_b.clone(),
        m::ChangeEvent::Posted,
    );
    let private_work_log_item = build_notice_item(
        pair.ws_a.clone(),
        Some(pair.shared_thread.clone()),
        id::<ChangeId>(7292),
        m::ItemRef::WorkLogEntry(work_log_entry_id),
        pair.actor_b.clone(),
        m::ChangeEvent::Created,
    );
    let private_project_item = build_notice_item(
        pair.ws_a.clone(),
        Some(pair.shared_thread.clone()),
        id::<ChangeId>(7293),
        m::ItemRef::Project(project_id),
        pair.actor_b.clone(),
        m::ChangeEvent::Created,
    );

    let control_id: MessageId = id(7294);
    let mixed_work_log_id: MessageId = id(7295);
    let mixed_project_id: MessageId = id(7296);

    assert!(matches!(
        runtime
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

    let welcome_ids = runtime
        .windowed_welcome_ids(&pair.caller_b.token)
        .await
        .unwrap()
        .expect("expected Ready welcome page");
    assert!(welcome_ids.contains(&control_id));
    assert!(!welcome_ids.contains(&mixed_work_log_id));
    assert!(!welcome_ids.contains(&mixed_project_id));
    assert_eq!(
        runtime
            .prepare_windowed_delivery_status(&pair.caller_b.token, &control_id)
            .await
            .unwrap(),
        "ready"
    );
    assert_eq!(
        runtime
            .prepare_windowed_delivery_status(&pair.caller_b.token, &mixed_work_log_id)
            .await
            .unwrap(),
        "ineligible"
    );
    assert_eq!(
        runtime
            .prepare_windowed_delivery_status(&pair.caller_b.token, &mixed_project_id)
            .await
            .unwrap(),
        "ineligible"
    );

    pair.close().await;
}
