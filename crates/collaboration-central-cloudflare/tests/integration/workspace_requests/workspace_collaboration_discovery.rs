//! Dual-host V1 parity (Workerd DO/SQLite): O(1) shared-thread discovery across 100 / 1,000 / 10,000
//! unshared threads, lossless composite-cursor multi-peer pagination (`limit = 1`),
//! `EXPLAIN QUERY PLAN` on both first-page and cursor-page lookups on real Workerd DO SQLite,
//! and live privacy of internal projects, internal work logs (via notice-eligible due-window firing),
//! and uninvited threads.
use super::support::*;
use super::workspace_collaboration::{
    SessionSeed, create_named_workspace, person_caller, resolve_session_actor_id,
    seed_allowance_and_session,
};
use super::workspace_collaboration_checkpoints::CrossWorkspacePair;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use collaboration_central_conformance::signin_fixtures as signed;
use collaboration_central_core::{
    LIST_SHARED_THREADS_BY_INVITED_AFTER_SQL, LIST_SHARED_THREADS_BY_INVITED_SQL,
};
use std::sync::atomic::Ordering;
use workspace_ids::{MachineId, SessionRef, ThreadId, WorkspaceId};
use workspace_model as m;
use workspace_model::workspace_collaboration_wire::{
    CollaborationPageLimit, WorkspaceCollaborationAnswer, WorkspaceCollaborationCommand,
    WorkspaceCollaborationOperation, WorkspaceCollaborationResult,
};

#[tokio::test]
async fn o1_shared_thread_discovery_across_100_1000_10000_unshared_threads_and_privacy() {
    let fixture = Fixture::new().await;
    let org = fixture.caller.organization_id.clone();
    let runtime = fixture.host.central(&org).await;
    let owner = person_caller(signed::OWNER);

    let ws_a = fixture.workspace.clone();
    let ws_b = create_named_workspace(&fixture.host, &fixture.caller, 3201, "Invited Peer B").await;
    let ws_c = create_named_workspace(&fixture.host, &fixture.caller, 3250, "Invited Peer C").await;

    for (prop_req, acc_req, peer) in [(3202, 3203, &ws_b), (3251, 3252, &ws_c)] {
        let collab_id = match runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::Propose {
                    request_id: id(prop_req),
                    proposing_workspace_id: ws_a.clone(),
                    peer_workspace_id: peer.clone(),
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
                        request_id: id(acc_req),
                        collaboration_id: collab_id,
                        accepting_workspace_id: peer.clone(),
                    },
                })
                .await
                .unwrap(),
            WorkspaceCollaborationResult::Done {
                answer: WorkspaceCollaborationAnswer::Accepted { .. }
            }
        ));
    }

    let area_a = fixture.area(3204).await;
    let invited_t1 = fixture.thread(3205, area_a.clone()).await;
    let invited_t2 = fixture.thread(3206, area_a.clone()).await;
    for (req, thread_id, peer) in [
        (3207, &invited_t1, &ws_b),
        (3208, &invited_t2, &ws_b),
        (3253, &invited_t1, &ws_c),
    ] {
        assert!(matches!(
            runtime
                .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                    caller: owner.clone(),
                    operation: WorkspaceCollaborationOperation::InviteWorkspaceToThread {
                        request_id: id(req),
                        host_workspace_id: ws_a.clone(),
                        thread_id: thread_id.clone(),
                        invited_workspace_id: peer.clone(),
                    },
                })
                .await
                .unwrap(),
            WorkspaceCollaborationResult::Done {
                answer: WorkspaceCollaborationAnswer::SharedThreadInvited { .. }
            }
        ));
    }

    // Lossless composite-cursor pagination on Workerd: limit = 1 across BOTH peers sharing
    // invited_t1 -> zero drops, zero duplicates!
    let mut collected: Vec<(WorkspaceId, ThreadId, WorkspaceId)> = Vec::new();
    let mut cursor = None;
    loop {
        match runtime
            .execute_workspace_collaboration(WorkspaceCollaborationCommand {
                caller: owner.clone(),
                operation: WorkspaceCollaborationOperation::ListSharedThreads {
                    workspace_id: ws_a.clone(),
                    peer_workspace_id: None,
                    limit: CollaborationPageLimit::new(1).unwrap(),
                    after: cursor.clone(),
                },
            })
            .await
            .unwrap()
        {
            WorkspaceCollaborationResult::Done {
                answer:
                    WorkspaceCollaborationAnswer::SharedThreadsListed {
                        after,
                        invitations,
                        next_after,
                        ..
                    },
            } => {
                assert_eq!(after, cursor);
                assert_eq!(invitations.len(), 1);
                let item = &invitations[0];
                collected.push((
                    item.host_workspace_id().clone(),
                    item.thread_id().clone(),
                    item.invited_workspace_id().clone(),
                ));
                match next_after {
                    Some(next) => cursor = Some(next),
                    None => break,
                }
            }
            other => panic!("expected SharedThreadsListed page on Workerd, got {other:?}"),
        }
    }
    let mut expected_all = vec![
        (ws_a.clone(), invited_t1.clone(), ws_b.clone()),
        (ws_a.clone(), invited_t1.clone(), ws_c.clone()),
        (ws_a.clone(), invited_t2.clone(), ws_b.clone()),
    ];
    expected_all.sort_by(|l, r| {
        l.1.cmp(&r.1)
            .then_with(|| l.0.cmp(&r.0))
            .then_with(|| l.2.cmp(&r.2))
    });
    assert_eq!(
        collected, expected_all,
        "Workerd limit=1 pagination must return every (host, thread, peer) tuple losslessly"
    );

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
                    after: None,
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

    // EXPLAIN QUERY PLAN on real Workerd DO SQLite asserts index lookup with zero SCAN
    // on BOTH first-page and cursor-page discovery queries!
    static FIRST_PLAN_SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let first_plan_sql: &'static str = FIRST_PLAN_SQL
        .get_or_init(|| format!("EXPLAIN QUERY PLAN {LIST_SHARED_THREADS_BY_INVITED_SQL}"))
        .as_str();
    static AFTER_PLAN_SQL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    let after_plan_sql: &'static str = AFTER_PLAN_SQL
        .get_or_init(|| format!("EXPLAIN QUERY PLAN {LIST_SHARED_THREADS_BY_INVITED_AFTER_SQL}"))
        .as_str();
    for (label, sql, args) in [
        (
            "first page",
            first_plan_sql,
            vec![
                text(&ws_b),
                text(&ws_a),
                SqlValue::Integer(100_i64.try_into().unwrap()),
            ],
        ),
        (
            "cursor page",
            after_plan_sql,
            vec![
                text(&ws_b),
                text(&ws_a),
                text(&invited_t1),
                text(&ws_a),
                text(&ws_b),
                SqlValue::Integer(100_i64.try_into().unwrap()),
            ],
        ),
    ] {
        let plan = runtime
            .statement_host()
            .read(Statement { sql, args })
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
            "expected index workspace_shared_threads_by_invited on Workerd {label}, got {details:?}"
        );
        assert!(
            details.iter().all(|detail| !detail.contains("SCAN")),
            "unexpected full table SCAN on Workerd {label}: {details:?}"
        );
    }

    // Privacy while Active: internal project role grant, notice-eligible internal work log
    // due-window firing, and uninvited thread produce ZERO notices for a registered ws_b session.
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

    // Make actor_b genuinely notice-eligible for the real WorkLogEntry change in ws_a via
    // a due notification window so firing it actively exercises CP2's InternalWorkLog guard.
    let work_log_reply = call(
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
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::Created {
        item: m::ItemRef::WorkLogEntry(entry_id),
        position: work_log_pos,
    }) = work_log_reply.result
    else {
        panic!("expected WorkLogEntry created, got {work_log_reply:?}");
    };
    let work_log_change_rows = runtime
        .inspect_workspace(
            &ws_a,
            Statement {
                sql: "SELECT change_id FROM workspace_changes WHERE position = ? AND item_kind = 'workLogEntry' AND item_id = ?",
                args: vec![
                    SqlValue::Integer(
                        i64::try_from(work_log_pos.get())
                            .unwrap()
                            .try_into()
                            .unwrap(),
                    ),
                    text(&entry_id),
                ],
            },
        )
        .await
        .unwrap();
    let SqlValue::Text(work_log_change_id) = &work_log_change_rows.rows[0][0] else {
        panic!("expected work log change_id");
    };
    let window_id: workspace_ids::NotificationWindowId = id(3340);
    let window_item_id: workspace_ids::NotificationWindowItemId = id(3341);
    let due_entry_id: WorkspaceId = id(3342);
    let now_ts =
        chrono::DateTime::from_timestamp_millis(fixture.clock.0.load(Ordering::SeqCst)).unwrap();
    let due_ts =
        chrono::DateTime::from_timestamp((now_ts.timestamp().div_euclid(900) + 1) * 900, 0)
            .unwrap();
    let now_str = now_ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let due_str = due_ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let due_ms = SqlValue::Integer(due_ts.timestamp_millis().try_into().unwrap());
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
                                text(&actor_b),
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
                            sql: "INSERT INTO mail_notification_window_items(window_item_id, window_id, workspace_id, thread_id, change_id, created_at, updated_at) VALUES (?, ?, ?, NULL, ?, ?, ?)",
                            args: vec![
                                text(&window_item_id),
                                text(&window_id),
                                text(&ws_a),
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

    fixture.clock.0.fetch_add(960_000, Ordering::SeqCst);
    let _ = runtime.after_event().await.unwrap();
    let remaining_windows = runtime
        .statement_host()
        .read(Statement {
            sql: "SELECT COUNT(*) FROM mail_notification_windows WHERE recipient_actor = ?",
            args: vec![text(&actor_b)],
        })
        .await
        .unwrap();
    assert_eq!(
        remaining_windows.rows,
        vec![vec![SqlValue::Integer(0.try_into().unwrap())]],
        "Workerd work-log notification window must have fired and been removed by CP2"
    );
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

    super::workspace_collaboration_regressions::verify_corrupt_collaboration_rows_rejected_by_checkpoints_and_discovery().await;
    verify_mismatched_invitation_collaboration_id_rejected_by_cp2_and_cp3().await;
    verify_shared_thread_link_and_reference_notices_admitted().await;
}

async fn verify_mismatched_invitation_collaboration_id_rejected_by_cp2_and_cp3() {
    let mut pair = CrossWorkspacePair::setup(9100).await;
    let org = pair.fixture.caller.organization_id.clone();
    let runtime = pair.fixture.host.central(&org).await;
    let owner = person_caller(signed::OWNER);

    let ws_c = create_named_workspace(
        &pair.fixture.host,
        &pair.fixture.caller,
        9180,
        "Workerd Peer C",
    )
    .await;
    let WorkspaceCollaborationResult::Done {
        answer: WorkspaceCollaborationAnswer::Proposed {
            collaboration: ac, ..
        },
    } = runtime
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Propose {
                request_id: id(9181),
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
                    request_id: id(9182),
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

    pair.post_shared_thread_for_b(9183, "Workerd healthy notice before collab-id mismatch")
        .await;
    pair.fixture.clock.0.fetch_add(960_000, Ordering::SeqCst);
    let _ = runtime.after_event().await.unwrap();
    let notice_id = pair.latest_notice_id_for_b().await;
    pair.refresh_callers();
    assert_eq!(
        runtime
            .prepare_windowed_delivery_status(&pair.caller_b.token, &notice_id)
            .await
            .unwrap(),
        "ready"
    );

    assert!(matches!(
        runtime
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

    // CP3 MUST reject mismatched collaboration_id with StoreFailure::Corrupt.
    assert!(matches!(
        runtime.windowed_welcome_ids(&pair.caller_b.token).await,
        Err(StoreFailure::Corrupt { .. })
    ));
    assert!(matches!(
        runtime
            .prepare_windowed_delivery_status(&pair.caller_b.token, &notice_id)
            .await,
        Err(StoreFailure::Corrupt { .. })
    ));

    // CP2 MUST reject mismatched collaboration_id (drain returns Corrupt, zero windows opened).
    pair.post_shared_thread_for_b(9184, "Workerd post blocked by mismatched collab_id")
        .await;
    assert!(matches!(
        runtime.drain_workspace(&pair.ws_a).await,
        Err(StoreFailure::Corrupt { .. })
    ));
    let windows = runtime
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

    // Discovery also returns Corrupt.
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

async fn verify_shared_thread_link_and_reference_notices_admitted() {
    let mut pair = CrossWorkspacePair::setup(9200).await;
    let org = pair.fixture.caller.organization_id.clone();
    let runtime = pair.fixture.host.central(&org).await;

    let link_reply = call(
        &pair.fixture.host,
        &pair.fixture.caller,
        Some(pair.ws_a.clone()),
        9280,
        m::WorkspaceOperation::AddLink {
            source: m::ReferenceSource::Thread(pair.shared_thread.clone()),
            url: "https://example.invalid/workerd-shared-doc".to_owned(),
            title: "Workerd shared thread link".to_owned(),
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
        9281,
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

    let link_rows = runtime
        .inspect_workspace(
            &pair.ws_a,
            Statement {
                sql: "SELECT change_id, thread_id FROM workspace_changes WHERE position = ? AND item_kind = 'link' AND item_id = ?",
                args: vec![
                    SqlValue::Integer(
                        i64::try_from(link_pos.get()).unwrap().try_into().unwrap(),
                    ),
                    text(&link_id),
                ],
            },
        )
        .await
        .unwrap();
    let SqlValue::Text(link_change_id) = &link_rows.rows[0][0] else {
        panic!("expected link change_id");
    };
    assert_eq!(link_rows.rows[0][1], text(&pair.shared_thread));

    let ref_rows = runtime
        .inspect_workspace(
            &pair.ws_a,
            Statement {
                sql: "SELECT change_id, thread_id FROM workspace_changes WHERE position = ? AND item_kind = 'reference' AND item_id = ?",
                args: vec![
                    SqlValue::Integer(
                        i64::try_from(ref_pos.get()).unwrap().try_into().unwrap(),
                    ),
                    text(&reference_id),
                ],
            },
        )
        .await
        .unwrap();
    let SqlValue::Text(ref_change_id) = &ref_rows.rows[0][0] else {
        panic!("expected reference change_id");
    };
    assert_eq!(ref_rows.rows[0][1], text(&pair.shared_thread));

    let now_ts =
        chrono::DateTime::from_timestamp_millis(pair.fixture.clock.0.load(Ordering::SeqCst))
            .unwrap();
    let due_ts =
        chrono::DateTime::from_timestamp((now_ts.timestamp().div_euclid(900) + 1) * 900, 0)
            .unwrap();
    let now_str = now_ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let due_str = due_ts.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let due_ms = SqlValue::Integer(due_ts.timestamp_millis().try_into().unwrap());
    let window_id: workspace_ids::NotificationWindowId = id(9282);
    let item_link_id: workspace_ids::NotificationWindowItemId = id(9283);
    let item_ref_id: workspace_ids::NotificationWindowItemId = id(9284);
    let due_entry_id: WorkspaceId = id(9285);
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
                                text(&item_link_id),
                                text(&window_id),
                                text(&pair.ws_a),
                                text(&pair.shared_thread),
                                text(link_change_id),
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
                                text(ref_change_id),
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
    assert_eq!(pair.mail_count_for_b("notice").await, 1);
    let notice_id = pair.latest_notice_id_for_b().await;

    pair.refresh_callers();
    let welcome_ids = runtime
        .windowed_welcome_ids(&pair.caller_b.token)
        .await
        .unwrap()
        .expect("expected Ready welcome page");
    assert!(welcome_ids.contains(&notice_id));
    assert_eq!(
        runtime
            .prepare_windowed_delivery_status(&pair.caller_b.token, &notice_id)
            .await
            .unwrap(),
        "ready"
    );

    pair.close().await;
}
