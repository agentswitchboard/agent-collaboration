use super::*;
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, StatementBatch,
};

#[tokio::test]
async fn non_agent_addressees_are_counted_as_skipped_and_change_remains_in_workspace() {
    let f = Fixture::new().await;
    let area = f.area(7220).await;
    let thread = f.thread(7221, area.clone()).await;
    let (observer, agent) = joined_observer(&f, &thread).await;
    let person: m::ActorIdentityId = id(7222);
    let other_person: m::ActorIdentityId = id(7223);
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let stamp = "2026-11-13T00:00:00Z";
    let statements = [(&person, id::<m::PersonId>(7224)), (&other_person, id::<m::PersonId>(7234))]
        .into_iter()
        .flat_map(|(actor, person)| [
            GuardedStatement {
                statement: Statement {
                    sql: "INSERT INTO actor_identities(actor_id,actor_kind,created_at,updated_at) VALUES (?,'person',?,?)",
                    args: vec![text(actor),text(stamp),text(stamp)],
                },
                expect: RowExpectation::Exactly(1),
            },
            GuardedStatement {
                statement: Statement {
                    sql: "INSERT INTO actor_persons(actor_id,person_id,created_at,updated_at) VALUES (?,?,?,?)",
                    args: vec![text(actor),text(person),text(stamp),text(stamp)],
                },
                expect: RowExpectation::Exactly(1),
            },
        ]).collect();
    assert!(matches!(
        runtime
            .runtime()
            .statement_host()
            .run_batch(StatementBatch {
                statements,
                alarm: AlarmUpdate::Unchanged
            })
            .await
            .unwrap(),
        BatchOutcome::Applied { .. }
    ));
    for (number, actor) in [(7225, &person), (7226, &other_person)] {
        f.workspace_batch("INSERT INTO workspace_thread_members(thread_member_id,thread_id,actor_identity_id,member_role,notifications,left_at,created_at,updated_at,created_position) VALUES (?,?,?,'observer',1,NULL,?,?,(SELECT COALESCE(MAX(created_position),0)+1 FROM workspace_thread_members))", vec![text(id::<m::ThreadMemberId>(number)), text(&thread), text(actor), text("2026-11-13T00:00:00Z"), text("2026-11-13T00:00:00Z")]).await;
    }
    let mut held = runtime
        .runtime()
        .pause_points()
        .hold(&f.workspace, PausePoint::AfterStoreApplied);
    let pending = tokio::spawn({
        let runtime = runtime.clone();
        let caller = f.caller.clone();
        let workspace = f.workspace.clone();
        let operation = post(
            &thread,
            [&person, &other_person, &agent]
                .into_iter()
                .map(|actor| m::Addressee::Actor {
                    actor_identity_id: actor.clone(),
                })
                .collect(),
        );
        async move {
            runtime
                .request(
                    &caller,
                    m::WorkspaceRequest {
                        request_id: Some(id(7227)),
                        workspace_id: Some(workspace),
                        operation,
                    },
                )
                .await
        }
    });
    held.until_held().await;
    pending.abort();
    let _ = pending.await;
    drop(held);
    let result = runtime.drain_workspace(&f.workspace).await.unwrap();
    assert_eq!(result.skipped_recipients, 2);
    assert_eq!(result.notices_queued, 0);
    assert_eq!(result.window_items_added, 1);
    let rows = runtime.runtime().statement_host().read(Statement { sql: "SELECT w.recipient_actor FROM mail_notification_window_items i JOIN mail_notification_windows w ON w.window_id=i.window_id WHERE i.thread_id=? AND i.change_id=(SELECT MAX(change_id) FROM mail_notification_window_items WHERE thread_id=i.thread_id)", args: vec![text(&thread)] }).await.unwrap();
    assert_eq!(rows.rows, vec![vec![text(&agent)]]);
    let workspace_rows = runtime.runtime().inspect_workspace(&f.workspace, Statement {
        sql: "SELECT c.position,m.actor_identity_id FROM workspace_changes c JOIN workspace_thread_members m ON m.thread_id=c.thread_id WHERE c.change_kind='posted' AND c.thread_id=? AND c.position=(SELECT MAX(position) FROM workspace_changes WHERE thread_id=c.thread_id AND change_kind='posted') AND m.actor_identity_id IN (?,?) AND m.left_at IS NULL AND m.notifications=1 ORDER BY m.actor_identity_id",
        args: vec![text(&thread), text(&person), text(&other_person)],
    }).await.unwrap();
    assert_eq!(workspace_rows.rows.len(), 2);
    assert_eq!(workspace_rows.rows[0][0], workspace_rows.rows[1][0]);
    assert_eq!(workspace_rows.rows[0][1], text(&person));
    assert_eq!(workspace_rows.rows[1][1], text(&other_person));
    let cursor = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT drained_through_position FROM mail_workspace_drains WHERE workspace_id=?",
            args: vec![text(&f.workspace)],
        })
        .await
        .unwrap();
    assert_eq!(cursor.rows[0][0], workspace_rows.rows[0][0]);
    let SqlValue::Integer(position) = &workspace_rows.rows[0][0] else {
        panic!("posted position")
    };
    let posted_position: m::ChangePosition =
        u64::try_from(position.get()).unwrap().try_into().unwrap();
    let mut person_caller = f.caller.clone();
    person_caller = collaboration_central_core::WorkspaceCaller::new(
        person_caller.connection().clone(),
        m::Caller::Person {
            machine_id: f.caller.caller().machine_id().clone(),
            person_id: id(7224),
        },
    )
    .unwrap();
    for caller in [&person_caller, &observer] {
        let reply = call(
            &f.host,
            caller,
            Some(f.workspace.clone()),
            0,
            m::WorkspaceOperation::Inbox {
                thread_id: None,
                after: None,
                limit: 100.try_into().unwrap(),
            },
        )
        .await;
        let m::WorkspaceResult::Done(m::WorkspaceAnswer::Inbox { entries, .. }) = reply.result
        else {
            panic!("inbox refused: {reply:?}")
        };
        assert!(
            entries
                .iter()
                .any(|entry| entry.position == posted_position),
            "posted change missing from inbox: {entries:?}"
        );
    }
    f.host.close().await;
}
