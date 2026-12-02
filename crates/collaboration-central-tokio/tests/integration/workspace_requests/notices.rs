//! Native notice decisions and durable drain coordination.
use super::{SqlValue, Statement, support::*};
use collaboration_central_core::WorkspaceCaller;

use fleet_runtime::PausePoint;
use router_clock::RuntimeClock;
use workspace_model as m;

async fn joined_observer(
    f: &Fixture,
    thread: &m::ThreadId,
) -> (WorkspaceCaller, m::ActorIdentityId) {
    let mut observer = f.caller.clone();
    let mut address = session(&observer);
    address.session_id = "notice-observer".to_owned().try_into().unwrap();
    observer = collaboration_central_core::WorkspaceCaller::new(
        observer.connection().clone(),
        m::Caller::Session(address),
    )
    .unwrap();
    let joined = call(
        &f.host,
        &observer,
        Some(f.workspace.clone()),
        7100,
        m::WorkspaceOperation::JoinThread {
            thread_id: thread.clone(),
            role: m::MemberRole::Observer,
        },
    )
    .await;
    assert!(matches!(
        joined.result,
        m::WorkspaceResult::Done(m::WorkspaceAnswer::Updated { .. })
    ));
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let actors = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT actor_identity_id,identity FROM access_actor_identities",
            args: vec![],
        })
        .await
        .unwrap();
    let actor = actors
        .rows
        .iter()
        .find_map(|row| match (&row[0], &row[1]) {
            (SqlValue::Text(id), SqlValue::Text(identity))
                if identity.contains("notice-observer") =>
            {
                Some(id.parse().unwrap())
            }
            _ => None,
        })
        .unwrap();
    (observer, actor)
}

/// Each recipient's window commits on its own. Hold each window commit in turn
/// until `recipient`'s notice for `thread` exists; the returned pause is held.
async fn hold_until_notice_fired<
    H: fleet_runtime_ports::CentralStore,
    S: fleet_runtime_ports::WorkspaceStores,
>(
    runtime: &fleet_runtime::FleetRuntime<H, S>,
    mut fired: fleet_runtime::HeldPause,
    recipient: &m::ActorIdentityId,
    thread: &m::ThreadId,
) -> fleet_runtime::HeldPause {
    loop {
        fired.until_held().await;
        let queued = runtime
            .statement_host()
            .read(Statement {
                sql: "SELECT COUNT(*) FROM mail_messages WHERE recipient_actor=? AND source_thread_id=? AND message_kind='notice'",
                args: vec![text(recipient), text(thread)],
            })
            .await
            .unwrap();
        if queued.rows[0][0] != SqlValue::Integer(0.try_into().unwrap()) {
            return fired;
        }
        let next = runtime
            .pause_points()
            .hold_central(PausePoint::AfterTimerCommit);
        fired.release();
        fired = next;
    }
}

fn post(thread: &m::ThreadId, addressees: Vec<m::Addressee>) -> m::WorkspaceOperation {
    m::WorkspaceOperation::ThreadPost {
        thread_id: thread.clone(),
        body: "Notice activity".to_owned().try_into().unwrap(),
        addressees,
    }
}

#[tokio::test]
async fn first_activity_fixes_window_and_addressed_posts_join_the_session_batch() {
    let f = Fixture::new().await;
    let area = f.area(7101).await;
    let thread = f.thread(7102, area).await;
    let (_, actor) = joined_observer(&f, &thread).await;
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let first_time = f.clock.utc_now();
    created(f.call(7103, post(&thread, vec![])).await);
    let read_window = || Statement {
        sql: "SELECT first_activity_at,due_at,(SELECT COUNT(*) FROM mail_notification_window_items i WHERE i.window_id=w.window_id) FROM mail_notification_windows w WHERE recipient_actor=? AND window_id IN (SELECT window_id FROM mail_notification_window_items WHERE thread_id=?)",
        args: vec![text(&actor), text(&thread)],
    };
    let first = runtime
        .runtime()
        .statement_host()
        .read(read_window())
        .await
        .unwrap();
    assert_eq!(first.rows.len(), 1);
    let (SqlValue::Text(start), SqlValue::Text(due)) = (&first.rows[0][0], &first.rows[0][1])
    else {
        panic!("window timestamps")
    };
    let start = chrono::DateTime::parse_from_rfc3339(start).unwrap();
    let due = chrono::DateTime::parse_from_rfc3339(due).unwrap();
    assert_eq!(start.timestamp_millis(), first_time.timestamp_millis());
    assert_eq!(
        due.timestamp(),
        (start.timestamp().div_euclid(900) + 1) * 900
    );
    assert_eq!(first.rows[0][2], SqlValue::Integer(1.try_into().unwrap()));
    f.advance(std::time::Duration::from_secs(60)).await;
    created(f.call(7104, post(&thread, vec![])).await);
    let second = runtime
        .runtime()
        .statement_host()
        .read(read_window())
        .await
        .unwrap();
    assert_eq!(&second.rows[0][..2], &first.rows[0][..2]);
    assert_eq!(second.rows[0][2], SqlValue::Integer(2.try_into().unwrap()));
    created(
        f.call(
            7105,
            post(
                &thread,
                vec![m::Addressee::Actor {
                    actor_identity_id: actor.clone(),
                }],
            ),
        )
        .await,
    );
    let after_addressed = runtime
        .runtime()
        .statement_host()
        .read(read_window())
        .await
        .unwrap();
    assert_eq!(
        after_addressed.rows[0][2],
        SqlValue::Integer(3.try_into().unwrap())
    );
    let messages = runtime.runtime().statement_host().read(Statement { sql: "SELECT COUNT(*) FROM mail_messages WHERE recipient_actor=? AND source_thread_id=? AND message_kind='notice' AND state='queued'", args: vec![text(&actor), text(&thread)] }).await.unwrap();
    assert_eq!(
        messages.rows,
        vec![vec![SqlValue::Integer(0.try_into().unwrap())]]
    );
    f.host.close().await;
}

#[tokio::test]
async fn concurrent_drains_hold_workspace_turn_and_do_not_duplicate_notice() {
    let f = Fixture::new().await;
    let area = f.area(7110).await;
    let thread = f.thread(7111, area).await;
    let (_, actor) = joined_observer(&f, &thread).await;
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let mut held = runtime
        .runtime()
        .pause_points()
        .hold(&f.workspace, PausePoint::BeforeDrainCommit);
    let first = tokio::spawn({
        let runtime = runtime.clone();
        let caller = f.caller.clone();
        let workspace = f.workspace.clone();
        let operation = post(
            &thread,
            vec![m::Addressee::Actor {
                actor_identity_id: actor.clone(),
            }],
        );
        async move {
            runtime
                .request(
                    &caller,
                    m::WorkspaceRequest {
                        request_id: Some(id(7112)),
                        workspace_id: Some(workspace),
                        operation,
                    },
                )
                .await
                .unwrap()
        }
    });
    held.until_held().await;
    let second = tokio::spawn({
        let runtime = runtime.clone();
        let workspace = f.workspace.clone();
        async move { runtime.drain_workspace(&workspace).await.unwrap() }
    });
    runtime
        .runtime()
        .workspace_turns()
        .until_waiting(&f.workspace, 1)
        .await;
    assert!(!second.is_finished());
    held.release();
    assert!(matches!(
        first.await.unwrap().result,
        m::WorkspaceResult::Done(m::WorkspaceAnswer::Created { .. })
    ));
    let drained = second.await.unwrap();
    assert_eq!(drained.notices_queued, 0);
    f.advance(std::time::Duration::from_secs(900)).await;
    runtime.after_event().await.unwrap();
    let rows = runtime.runtime().statement_host().read(Statement { sql: "SELECT COUNT(*) FROM mail_messages WHERE recipient_actor=? AND source_thread_id=? AND message_kind='notice'", args: vec![text(&actor), text(&thread)] }).await.unwrap();
    assert_eq!(
        rows.rows,
        vec![vec![SqlValue::Integer(1.try_into().unwrap())]]
    );
    // Bypass the drain turn to exercise the independent source/recipient index.
    use central_storage::{AlarmUpdate, GuardedStatement, RowExpectation, StatementBatch};
    let duplicate = runtime.runtime().statement_host().run_batch(StatementBatch {
        statements: vec![GuardedStatement {
            statement: Statement {
                sql: "INSERT INTO mail_messages(message_id,sender,target_machine_id,target_session,message_kind,body,state,failure_reason,source_change_id,recipient_actor,source_workspace_id,source_thread_id,created_at,updated_at) SELECT ?,sender,target_machine_id,target_session,message_kind,body,state,failure_reason,source_change_id,recipient_actor,source_workspace_id,source_thread_id,created_at,updated_at FROM mail_messages WHERE message_kind='notice' AND source_thread_id=? AND recipient_actor=?",
                args: vec![text(id::<m::WorkspaceId>(7113)), text(&thread), text(&actor)],
            },
            expect: RowExpectation::Exactly(1),
        }], alarm: AlarmUpdate::Unchanged,
    }).await;
    assert!(
        matches!(
            &duplicate,
            Ok(central_storage::BatchOutcome::ConstraintViolated {
                index: 0,
                kind: central_storage::ConstraintKind::Unique
            })
        ),
        "the source/recipient index must reject a duplicate: {duplicate:?}"
    );
    f.host.close().await;
}

#[tokio::test]
async fn leave_notifications_off_and_resolution_cancel_notices_but_keep_direct_mail() {
    use workspace_model::central_mail::{
        CentralMailOperation, CentralMailRequest, CentralMailResult,
    };
    for action in 0..3 {
        let f = Fixture::new().await;
        let area = f.area(7120).await;
        let thread = f.thread(7121, area).await;
        let (observer, actor) = joined_observer(&f, &thread).await;
        created(f.call(7122, post(&thread, vec![])).await);
        created(
            f.call(
                7123,
                post(
                    &thread,
                    vec![m::Addressee::Actor {
                        actor_identity_id: actor.clone(),
                    }],
                ),
            )
            .await,
        );
        let sent = f
            .host
            .request_central(
                &f.caller,
                CentralMailRequest {
                    request_id: id(7124),
                    operation: CentralMailOperation::SendMessage {
                        to: session(&observer),
                        body: "Direct message".to_owned().try_into().unwrap(),
                        delivery: workspace_model::central_mail::MessageDelivery::Auto,
                        reply_to: None,
                        sent_at: "2100-01-01T00:00:00Z".parse().unwrap(),
                    },
                },
            )
            .await
            .unwrap();
        assert!(matches!(sent, CentralMailResult::Done(_)));
        let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
        let before = runtime.runtime().statement_host().read(Statement { sql: "SELECT (SELECT COUNT(*) FROM mail_notification_window_items i JOIN mail_notification_windows w ON w.window_id=i.window_id WHERE w.recipient_actor=? AND i.thread_id=?), (SELECT COUNT(*) FROM mail_messages WHERE recipient_actor=? AND source_thread_id=? AND message_kind='notice' AND state='queued'), (SELECT COUNT(*) FROM mail_messages WHERE message_kind='direct' AND state='queued')", args: vec![text(&actor), text(&thread), text(&actor), text(&thread)] }).await.unwrap();
        assert_eq!(
            before.rows,
            vec![vec![
                SqlValue::Integer(2.try_into().unwrap()),
                SqlValue::Integer(0.try_into().unwrap()),
                SqlValue::Integer(1.try_into().unwrap())
            ]]
        );
        let (caller, operation) = match action {
            0 => (
                &observer,
                m::WorkspaceOperation::LeaveThread {
                    thread_id: thread.clone(),
                },
            ),
            1 => (
                &observer,
                m::WorkspaceOperation::SetNotifications {
                    thread_id: thread.clone(),
                    setting: m::NotificationSetting::Off,
                },
            ),
            _ => (
                &f.caller,
                m::WorkspaceOperation::ResolveThread {
                    thread_id: thread.clone(),
                    closing_post: None,
                },
            ),
        };
        let result = call(&f.host, caller, Some(f.workspace.clone()), 7125, operation).await;
        assert!(matches!(
            result.result,
            m::WorkspaceResult::Done(m::WorkspaceAnswer::Updated { .. })
        ));
        let after = runtime.runtime().statement_host().read(Statement { sql: "SELECT (SELECT COUNT(*) FROM mail_notification_windows WHERE recipient_actor=? AND window_id IN (SELECT window_id FROM mail_notification_window_items WHERE thread_id=?)), (SELECT COUNT(*) FROM mail_notification_window_items i JOIN mail_notification_windows w ON w.window_id=i.window_id WHERE w.recipient_actor=? AND i.thread_id=?), (SELECT COUNT(*) FROM mail_messages WHERE recipient_actor=? AND source_thread_id=? AND message_kind='notice' AND state='cancelled'), (SELECT COUNT(*) FROM mail_messages WHERE message_kind='direct' AND state='queued')", args: vec![text(&actor), text(&thread), text(&actor), text(&thread), text(&actor), text(&thread)] }).await.unwrap();
        assert_eq!(
            after.rows,
            vec![vec![
                SqlValue::Integer(0.try_into().unwrap()),
                SqlValue::Integer(0.try_into().unwrap()),
                SqlValue::Integer(0.try_into().unwrap()),
                SqlValue::Integer(1.try_into().unwrap())
            ]]
        );
        f.host.close().await;
    }
}

#[tokio::test]
async fn restart_driver_drains_applied_workspace_write_without_another_request() {
    use router_clock::ClockInstant;
    use std::time::Duration;
    let mut f = Fixture::new().await;
    let area = f.area(7130).await;
    let thread = f.thread(7131, area).await;
    let (_, actor) = joined_observer(&f, &thread).await;
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let mut held = runtime
        .runtime()
        .pause_points()
        .hold(&f.workspace, PausePoint::AfterStoreApplied);
    let request = tokio::spawn({
        let runtime = runtime.clone();
        let caller = f.caller.clone();
        let workspace = f.workspace.clone();
        let operation = post(
            &thread,
            vec![m::Addressee::Actor {
                actor_identity_id: actor.clone(),
            }],
        );
        async move {
            runtime
                .request(
                    &caller,
                    m::WorkspaceRequest {
                        request_id: Some(id(7132)),
                        workspace_id: Some(workspace),
                        operation,
                    },
                )
                .await
        }
    });
    held.until_held().await;
    let before = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT drain_due_at FROM mail_workspace_drains WHERE workspace_id=?",
            args: vec![text(&f.workspace)],
        })
        .await
        .unwrap();
    assert!(matches!(&before.rows[0][0], SqlValue::Text(_)));
    request.abort();
    let _ = request.await;
    drop(held);
    f.reopen().await;
    let reopened = f.host.central(f.caller.organization_id()).await.unwrap();
    let mut drained = reopened
        .runtime()
        .pause_points()
        .hold(&f.workspace, PausePoint::AfterDrainCommit);
    f.clock
        .not_due_check_now(ClockInstant::ZERO.after(Duration::from_secs(5)))
        .await;
    f.advance(Duration::from_secs(5)).await;
    drained.until_held().await;
    let rows = reopened.runtime().statement_host().read(Statement { sql: "SELECT drain_due_at,(SELECT COUNT(*) FROM mail_notification_window_items i JOIN mail_notification_windows w ON w.window_id=i.window_id WHERE w.recipient_actor=? AND i.thread_id=?) FROM mail_workspace_drains WHERE workspace_id=?", args: vec![text(&actor), text(&thread), text(&f.workspace)] }).await.unwrap();
    assert_eq!(
        rows.rows,
        vec![vec![
            SqlValue::Null,
            SqlValue::Integer(1.try_into().unwrap())
        ]]
    );
    drained.release();
    f.host.close().await;
}

#[tokio::test]
async fn session_cadence_sets_nondefault_window_deadline() {
    use workspace_model::central_mail::{
        CentralMailAnswer, CentralMailOperation, CentralMailRequest, CentralMailResult,
    };
    let f = Fixture::new().await;
    let area = f.area(7140).await;
    let thread = f.thread(7141, area).await;
    let (observer, actor) = joined_observer(&f, &thread).await;
    let runtime = f.host.central(f.caller.organization_id()).await.unwrap();
    let defaults = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT notice_cadence FROM access_actor_identities WHERE actor_identity_id=?",
            args: vec![text(&actor)],
        })
        .await
        .unwrap();
    assert_eq!(defaults.rows, vec![vec![text("m15")]]);
    let changed = f
        .host
        .request_central(
            &observer,
            CentralMailRequest {
                request_id: id(7143),
                operation: CentralMailOperation::SetNoticeCadence {
                    cadence: m::NoticeCadence::M25,
                },
            },
        )
        .await
        .unwrap();
    assert_eq!(
        changed,
        CentralMailResult::Done(CentralMailAnswer::NoticeCadenceSet {
            cadence: m::NoticeCadence::M25
        })
    );
    let first_time = f.clock.utc_now();
    created(f.call(7142, post(&thread, vec![])).await);
    let rows = runtime.runtime().statement_host().read(Statement {
        sql: "SELECT first_activity_at,due_at FROM mail_notification_windows WHERE recipient_actor=?", args: vec![text(&actor)],
    }).await.unwrap();
    assert_eq!(rows.rows.len(), 1);
    assert_eq!(
        rows.rows[0],
        vec![
            text(first_time.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)),
            text(
                chrono::DateTime::from_timestamp(
                    (first_time.timestamp().div_euclid(1500) + 1) * 1500,
                    0
                )
                .unwrap()
                .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
            )
        ]
    );
    f.host.close().await;
}

mod alarm_isolation;
mod busy_central_turn;
mod busy_workspace;
mod control_clear_race;
mod corruption;
mod delivery_expiry;
mod drain_replay_isolation;
mod identities;
mod queued_cancel;
mod recovery;
mod roles;
mod windows;
mod workspace_outage;

mod engine_drain_origins;
mod engine_notice_units;
