//! Session-wide cadence and per-item cancellation through owning requests.
use super::*;
use m::workspace_collaboration_wire::{
    CollaborationCaller, WorkspaceCollaborationAnswer, WorkspaceCollaborationCommand,
    WorkspaceCollaborationOperation, WorkspaceCollaborationResult,
};

pub(super) async fn exercise_notice_cadences(f: &mut Fixture) {
    // Move the scenario epoch with a renewed signed statement and fresh machine connection.
    f.relocate_authority("2030-01-01T00:01:00Z".parse().unwrap())
        .await;
    let mut recipients = Vec::new();
    for (index, (cadence, seconds)) in [
        (m::NoticeCadence::M15, 900_i64),
        (m::NoticeCadence::M25, 1500),
        (m::NoticeCadence::M55, 3300),
    ]
    .into_iter()
    .enumerate()
    {
        let mut address = session(&f.caller);
        address.session_id = format!("cadence-{index}").try_into().unwrap();
        let (caller, _) = f.bind_fixture_session(address.clone(), &f.workspace).await;
        request(
            f,
            &caller,
            41000 + u32::try_from(index).unwrap(),
            Op::SetNoticeCadence { cadence },
        )
        .await;
        recipients.push((caller, address, cadence, seconds));
    }
    let created_workspace = workspace_request(
        f,
        &f.caller,
        None,
        41005,
        m::WorkspaceOperation::CreateWorkspace {
            name: name("Second cadence workspace"),
        },
    )
    .await;
    let m::WorkspaceResult::Done(m::WorkspaceAnswer::WorkspaceCreated { workspace: second }) =
        created_workspace.result
    else {
        panic!("second workspace")
    };
    let r = f.host.central(f.caller.organization_id()).await.unwrap();
    use central_storage::{AlarmUpdate, GuardedStatement, RowExpectation, StatementBatch};
    assert!(matches!(
        r.runtime()
            .statement_host()
            .run_batch(StatementBatch {
                statements: vec![GuardedStatement {
                    statement: Statement {
                        sql: collaboration_central_conformance::REPLACE_FIXTURE_ALLOWANCES_SQL,
                        args: vec![
                            text(
                                serde_json::to_string(&vec![
                                    f.workspace.clone(),
                                    second.workspace_id.clone()
                                ])
                                .unwrap()
                            ),
                            text(f.caller.caller().machine_id())
                        ]
                    },
                    expect: RowExpectation::Exactly(2)
                }],
                alarm: AlarmUpdate::Unchanged
            })
            .await
            .unwrap(),
        central_storage::BatchOutcome::Applied { .. }
    ));
    drop(r);
    let area = f.area(41010).await;
    let second_area = created(
        workspace_request(
            f,
            &f.caller,
            Some(second.workspace_id.clone()),
            41011,
            m::WorkspaceOperation::CreateArea {
                name: name("Second cadence area"),
                description: "Test description".to_owned().try_into().unwrap(),
            },
        )
        .await,
    );
    let m::ItemRef::Area(second_area) = second_area else {
        panic!("second area")
    };
    let r = f.host.central(f.caller.organization_id()).await.unwrap();
    let owner = CollaborationCaller::Person {
        person_id: collaboration_central_conformance::signin_fixtures::OWNER
            .parse()
            .unwrap(),
    };
    let proposed = r
        .execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Propose {
                request_id: id(41006),
                proposing_workspace_id: f.workspace.clone(),
                peer_workspace_id: second.workspace_id.clone(),
            },
        })
        .await
        .unwrap();
    let WorkspaceCollaborationResult::Done {
        answer: WorkspaceCollaborationAnswer::Proposed { collaboration, .. },
    } = proposed
    else {
        panic!("the notice fixture needs a proposed collaboration");
    };
    assert!(matches!(
        r.execute_workspace_collaboration(WorkspaceCollaborationCommand {
            caller: owner.clone(),
            operation: WorkspaceCollaborationOperation::Accept {
                request_id: id(41007),
                collaboration_id: collaboration.collaboration_id().clone(),
                accepting_workspace_id: second.workspace_id.clone(),
            },
        })
        .await
        .unwrap(),
        WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Accepted { .. },
        }
    ));
    let mut threads = Vec::new();
    for index in 0..10_u32 {
        let workspace = if index < 5 {
            f.workspace.clone()
        } else {
            second.workspace_id.clone()
        };
        let area = if index < 5 {
            area.clone()
        } else {
            second_area.clone()
        };
        let thread = created(
            workspace_request(
                f,
                &f.caller,
                Some(workspace.clone()),
                41020 + index,
                m::WorkspaceOperation::CreateThread {
                    area_id: area,
                    title: name(&format!("Cadence thread {index}")),
                    body: "First post".to_owned().try_into().unwrap(),
                    addressees: vec![],
                },
            )
            .await,
        );
        let m::ItemRef::Thread(thread) = thread else {
            panic!("thread")
        };
        if workspace == second.workspace_id {
            assert!(matches!(
                r.execute_workspace_collaboration(WorkspaceCollaborationCommand {
                    caller: owner.clone(),
                    operation: WorkspaceCollaborationOperation::InviteWorkspaceToThread {
                        request_id: id(41050 + index),
                        host_workspace_id: workspace.clone(),
                        thread_id: thread.clone(),
                        invited_workspace_id: f.workspace.clone(),
                    },
                })
                .await
                .unwrap(),
                WorkspaceCollaborationResult::Done {
                    answer: WorkspaceCollaborationAnswer::SharedThreadInvited { .. },
                }
            ));
        }
        for (recipient_index, (caller, _, _, _)) in recipients.iter().enumerate() {
            let reply = workspace_request(
                f,
                caller,
                Some(workspace.clone()),
                41100 + index * 3 + u32::try_from(recipient_index).unwrap(),
                m::WorkspaceOperation::JoinThread {
                    thread_id: thread.clone(),
                    role: m::MemberRole::Observer,
                },
            )
            .await;
            assert!(matches!(reply.result, m::WorkspaceResult::Done(_)));
        }
        threads.push((workspace, thread));
    }
    let start = now(f);
    let mut post_ids = Vec::new();
    for (index, (workspace, thread)) in threads.iter().enumerate() {
        advance_to(
            f,
            start + chrono::Duration::seconds(i64::try_from(index).unwrap() * 10),
        )
        .await;
        let item = created(
            workspace_request(
                f,
                &f.caller,
                Some(workspace.clone()),
                41200 + u32::try_from(index).unwrap(),
                m::WorkspaceOperation::ThreadPost {
                    thread_id: thread.clone(),
                    body: body(),
                    addressees: vec![],
                },
            )
            .await,
        );
        post_ids.push((workspace.clone(), item));
    }
    let r = f.host.central(f.caller.organization_id()).await.unwrap();
    let windows=r.runtime().statement_host().read(Statement{sql:collaboration_central_conformance::canonical_actor_readback!("SELECT COUNT(*) FROM mail_notification_windows WHERE recipient_actor IN (SELECT actor_identity_id FROM canonical_actors WHERE identity LIKE '%cadence-%')"),args:vec![]}).await.unwrap();
    assert_eq!(
        windows.rows,
        vec![vec![central_storage::SqlValue::Integer(
            3.try_into().unwrap()
        )]]
    );
    for (_, address, _, _) in &recipients {
        assert!(
            r.queued_for_session(address)
                .await
                .unwrap()
                .messages
                .is_empty()
        );
    }
    let drains = r
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT COUNT(*) FROM mail_workspace_drains WHERE drain_due_at IS NOT NULL",
            args: vec![],
        })
        .await
        .unwrap();
    assert_eq!(
        drains.rows,
        vec![vec![central_storage::SqlValue::Integer(
            0.try_into().unwrap()
        )]],
        "normal writes clear their safety preset"
    );
    let safety_mark = now(f) + chrono::Duration::seconds(5);
    let callbacks = r.runtime().alarm_completion_count();
    assert!(
        r.runtime().statement_host().alarm().unwrap().unix_millis()
            > safety_mark.timestamp_millis()
    );
    // A failed drive parks the driver on its next-mark retry, so it would never
    // check this alarm; fail loudly with its error instead of waiting forever.
    let failures = r.runtime().alarm_failures().len();
    tokio::select! {
        () = f
            .clock
            .not_due_check_now(f.clock.wall_deadline(r.runtime().statement_host().alarm().unwrap())) => {}
        () = r.runtime().until_alarm_failed(failures + 1) => panic!(
            "the alarm driver failed instead of checking its alarm: {:?}",
            r.runtime().alarm_failures()
        ),
    }
    assert!(
        r.runtime().alarm_failures().is_empty(),
        "earlier failed drives: {:?}",
        r.runtime().alarm_failures()
    );
    advance_to(f, safety_mark).await;
    assert_eq!(r.runtime().alarm_completion_count(), callbacks);
    drop(r);
    f.reopen().await;
    for (recipient_index, (_, address, _, _)) in recipients.iter().enumerate() {
        let due: m::Timestamp = [
            "2030-01-01T00:15:00Z",
            "2030-01-01T00:25:00Z",
            "2030-01-01T00:25:00Z",
        ][recipient_index]
            .parse()
            .unwrap();
        if now(f) < due {
            dispatch_to(f, due).await;
        }
        let r = f.host.central(f.caller.organization_id()).await.unwrap();
        let batch = r.queued_for_session(address).await.unwrap();
        assert_eq!(
            batch.messages.len(),
            1,
            "one batch across ten followed threads: {batch:?}"
        );
        let MessageBody::Notice { items } = &batch.messages[0].body else {
            panic!("notice body")
        };
        assert_eq!(items.len(), [30, 20, 10][recipient_index]);
        assert!(items.iter().all(|item| {
            threads.iter().any(|(workspace, thread)| {
                &item.workspace_id == workspace && item.thread_id.as_ref() == Some(thread)
            })
        }));
        for (workspace, item) in &post_ids {
            assert_eq!(
                items
                    .iter()
                    .filter(|notice| &notice.item == item && &notice.workspace_id == workspace)
                    .count(),
                1
            );
        }
        assert_eq!(batch.messages[0].created_at, due);
    }
    // Change M15 to M55 while a second complete cohort is pending, then reopen.
    advance_to(f, now(f) + chrono::Duration::seconds(1)).await;
    let mut second_posts = Vec::new();
    for (index, (workspace, thread)) in threads.iter().enumerate() {
        let post = created(
            workspace_request(
                f,
                &f.caller,
                Some(workspace.clone()),
                41300 + u32::try_from(index).unwrap(),
                m::WorkspaceOperation::ThreadPost {
                    thread_id: thread.clone(),
                    body: body(),
                    addressees: vec![],
                },
            )
            .await,
        );
        second_posts.push((workspace.clone(), thread.clone(), post));
    }
    let changed_due: m::Timestamp = "2030-01-01T01:20:00Z".parse().unwrap();
    assert!(matches!(
        request(
            f,
            &recipients[0].0,
            41380,
            Op::SetNoticeCadence {
                cadence: m::NoticeCadence::M55
            }
        )
        .await,
        Result::Done(Answer::NoticeCadenceSet {
            cadence: m::NoticeCadence::M55
        })
    ));
    // Replay the earlier M15 request while the newer M55 window is pending.
    assert_eq!(
        request(
            f,
            &recipients[0].0,
            41000,
            Op::SetNoticeCadence {
                cadence: m::NoticeCadence::M15
            }
        )
        .await,
        Result::Done(Answer::NoticeCadenceSet {
            cadence: m::NoticeCadence::M15
        })
    );
    let read_policy = || Statement {
        sql: collaboration_central_conformance::canonical_actor_readback!(
            "SELECT a.notice_cadence,w.due_at FROM canonical_actors a JOIN mail_notification_windows w ON w.recipient_actor=a.actor_identity_id WHERE a.identity LIKE '%cadence-0%'"
        ),
        args: vec![],
    };
    let r = f.host.central(f.caller.organization_id()).await.unwrap();
    let expected_policy = vec![vec![
        text("m55"),
        text(changed_due.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
    ]];
    assert_eq!(
        r.runtime()
            .statement_host()
            .read(read_policy())
            .await
            .unwrap()
            .rows,
        expected_policy
    );
    drop(r);
    f.reopen().await;
    let r = f.host.central(f.caller.organization_id()).await.unwrap();
    assert_eq!(
        r.runtime()
            .statement_host()
            .read(read_policy())
            .await
            .unwrap()
            .rows,
        expected_policy
    );
    assert!(
        r.queued_for_session(&recipients[0].1)
            .await
            .unwrap()
            .messages
            .len()
            == 1
    );
    drop(r);
    dispatch_to(f, changed_due).await;
    let r = f.host.central(f.caller.organization_id()).await.unwrap();
    let before = notice_contents(r.queued_for_session(&recipients[0].1).await.unwrap());
    assert_eq!(before.len(), 2);
    let second_items = &before[1].2;
    assert_eq!(second_items.len(), 10);
    for (workspace, thread, post) in &second_posts {
        assert_eq!(
            second_items
                .iter()
                .filter(|item| &item.workspace_id == workspace
                    && item.thread_id.as_ref() == Some(thread)
                    && &item.item == post)
                .count(),
            1
        );
    }
    drop(r);
    // Leave, switch notifications off, and resolve each remove exactly their source
    // while every other item, message id, creation time and workspace remains intact.
    for action in 0..3_u32 {
        let (workspace, thread) = &threads[usize::try_from(action).unwrap()];
        let operation = match action {
            0 => m::WorkspaceOperation::LeaveThread {
                thread_id: thread.clone(),
            },
            1 => m::WorkspaceOperation::SetNotifications {
                thread_id: thread.clone(),
                setting: m::NotificationSetting::Off,
            },
            _ => m::WorkspaceOperation::ResolveThread {
                thread_id: thread.clone(),
                closing_post: None,
            },
        };
        let caller = if action == 2 {
            &f.caller
        } else {
            &recipients[0].0
        };
        let r = f.host.central(f.caller.organization_id()).await.unwrap();
        let before = notice_contents(r.queued_for_session(&recipients[0].1).await.unwrap());
        drop(r);
        let reply = workspace_request(
            f,
            caller,
            Some(workspace.clone()),
            41400 + action,
            operation,
        )
        .await;
        assert!(matches!(reply.result, m::WorkspaceResult::Done(_)));
        let r = f.host.central(f.caller.organization_id()).await.unwrap();
        let after = notice_contents(r.queued_for_session(&recipients[0].1).await.unwrap());
        assert_retained_notices(before, after, workspace, thread);
    }
    sustained::exercise_continued_activity(f, &threads).await;
}
fn notice_contents(
    batch: workspace_model::central_mail::SessionQueue,
) -> Vec<(
    workspace_ids::MessageId,
    m::Timestamp,
    Vec<workspace_model::central_mail::NoticeItem>,
)> {
    batch
        .messages
        .into_iter()
        .map(|message| {
            let MessageBody::Notice { items } = message.body else {
                panic!("unexpected non-notice in cadence session")
            };
            (message.message_id, message.created_at, items)
        })
        .collect()
}
fn assert_retained_notices(
    before: Vec<(
        workspace_ids::MessageId,
        m::Timestamp,
        Vec<workspace_model::central_mail::NoticeItem>,
    )>,
    after: Vec<(
        workspace_ids::MessageId,
        m::Timestamp,
        Vec<workspace_model::central_mail::NoticeItem>,
    )>,
    workspace: &m::WorkspaceId,
    thread: &m::ThreadId,
) {
    let expected: Vec<_> = before
        .into_iter()
        .map(|(id, due, mut items)| {
            items.retain(|item| {
                &item.workspace_id != workspace || item.thread_id.as_ref() != Some(thread)
            });
            assert!(!items.is_empty());
            (id, due, items)
        })
        .collect();
    assert!(!expected.is_empty());
    assert!(
        expected
            .iter()
            .flat_map(|(_, _, items)| items)
            .any(|item| &item.workspace_id != workspace)
    );
    assert_eq!(after, expected);
}

mod sustained;
