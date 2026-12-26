//! V6 on workerd: an unpublishable decision rolls the request batch back and
//! fails the real handler, the upper range has no mark, a crash mid fan-out
//! redoes nothing, and a dropped or never-published alarm is re-published by
//! the next request's own event.
use super::super::{
    Statement,
    support::*,
    workerd_host::{AlarmReceipt, AlarmReceiptResult},
};
use super::engine_event_support::*;
use super::engine_probe_support::*;
use central_storage::{AlarmPublicationFailure, StoreFailure};
use collaboration_central_core::engine_probe::{
    EngineReceipt, EngineRequestOutcome, ProbeEvent, ProbeState,
};
use fleet_runtime::PausePoint;

/// A time with no later five-minute mark inside the portable range, yet far
/// enough below it that a due batch's look-ahead horizon is still supported.
const NO_LATER_MARK_UNIX_MILLIS: i64 = 9_223_372_000_000;

fn unpublishable() -> StoreFailure {
    StoreFailure::AlarmUnpublishable {
        reason: AlarmPublicationFailure::NoLaterGridMark,
    }
}
fn no_later_mark() -> Time {
    chrono::DateTime::from_timestamp_millis(NO_LATER_MARK_UNIX_MILLIS).unwrap()
}
fn fired() -> ProbeAnswer {
    EngineRequestOutcome::Answer {
        receipt: EngineReceipt::Applied {
            state: ProbeState::Fired,
        },
    }
}
async fn last_receipt(runtime: &Runtime) -> AlarmReceipt {
    let receipt: Option<AlarmReceipt> = runtime.control("raw-alarm-status", &()).await.unwrap();
    receipt.unwrap()
}

#[tokio::test]
async fn an_unpublishable_request_batch_rolls_back_inside_its_transaction() {
    let mut fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = now(&fixture);
    // The upper range needs organization authority live there. Relocate an hour
    // before it, with nothing due yet, while a later grid mark is publishable.
    set_now(
        &fixture,
        chrono::DateTime::from_timestamp_millis(NO_LATER_MARK_UNIX_MILLIS - 3_600_000).unwrap(),
    );
    fixture.caller =
        super::super::support::relocate_authority(&fixture.host, &fixture.caller).await;
    set_now(&fixture, start);
    let (overdue, overdue_group) = (probe_id(30000), probe_id(30001));
    seed_probe(
        &runtime,
        overdue,
        overdue_group,
        Some(at(start, 5, 0, 0)),
        "overdue",
    )
    .await;
    set_now(&fixture, no_later_mark());
    // A machine token minted at the edge itself.
    fixture.caller = super::super::support::fresh_auth(&fixture.host, &fixture.caller);

    use workspace_model::{
        NoticeCadence,
        central_mail::{CentralMailOperation, CentralMailRequest},
    };
    let snapshot = || Statement {
        sql: collaboration_central_conformance::canonical_actor_readback!(
            "SELECT actor_identity_id,notice_cadence,updated_at FROM canonical_actors ORDER BY actor_identity_id"
        ),
        args: vec![],
    };
    let before = runtime.read(snapshot()).await.unwrap();
    let result = fixture
        .host
        .request_central(
            &fixture.caller,
            CentralMailRequest {
                request_id: id(30002),
                operation: CentralMailOperation::SetNoticeCadence {
                    cadence: NoticeCadence::M55,
                },
            },
        )
        .await;

    assert_eq!(
        result,
        Err(unpublishable()),
        "the request's own batch could not decide its alarm"
    );
    assert_eq!(
        runtime.read(snapshot()).await.unwrap(),
        before,
        "the cadence write rolled back"
    );
    assert_eq!(receipts(&runtime, 30002).await, 0, "no receipt either");
    fixture.host.close().await;
}

#[tokio::test]
async fn with_no_later_mark_the_cold_handler_fails_and_fires_nothing() {
    let mut fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = now(&fixture);
    let (overdue, overdue_group) = (probe_id(30100), probe_id(30101));
    seed_probe(
        &runtime,
        overdue,
        overdue_group,
        Some(at(start, 5, 0, 0)),
        "overdue",
    )
    .await;
    set_now(&fixture, no_later_mark());
    fixture.reopen().await;
    let cold = fixture.host.cold_runtime(&fixture.caller.organization_id);
    let before = callbacks(&cold).await;

    let handled = cold.cold_alarm().await;

    assert_eq!(
        handled,
        Err(unpublishable()),
        "the handler returns the error"
    );
    let receipt = last_receipt(&cold).await;
    assert!(receipt.initialized_cold);
    assert!(matches!(
        receipt.result,
        AlarmReceiptResult::Error {
            failure: Some(StoreFailure::AlarmUnpublishable {
                reason: AlarmPublicationFailure::NoLaterGridMark
            }),
            ..
        }
    ));
    assert!(callbacks(&cold).await > before, "the real handler ran");
    // Reads go through a fresh runtime, whose startup publication fails the
    // same way; only the restored time lets the store be read back.
    set_now(&fixture, at(start, 1, 0, 0));
    let readable = fixture.host.central(&fixture.caller.organization_id).await;
    assert_eq!(
        probe_facts(&readable, overdue, overdue_group).await,
        vec![text("waiting"), integer(0), integer(0)],
        "no unit ran in the failed handler"
    );
    fixture.host.close().await;
}

#[tokio::test]
async fn a_crash_mid_fan_out_redoes_no_done_item_and_fires_the_rest_once() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = now(&fixture);
    let due = at(start, 5, 0, 0);
    let (done, done_group) = (probe_id(30200), probe_id(30201));
    let (committed, committed_group) = (probe_id(30202), probe_id(30203));
    let (loaded, loaded_group) = (probe_id(30204), probe_id(30205));
    seed_probe(&runtime, done, done_group, Some(due), "done").await;
    seed_probe(&runtime, committed, committed_group, Some(due), "committed").await;
    seed_probe(&runtime, loaded, loaded_group, Some(due), "loaded").await;
    let mut after_commit = runtime
        .pause_points()
        .hold_engine(PausePoint::AfterEngineCommit, &committed.to_string())
        .await;
    let mut after_load = runtime
        .pause_points()
        .hold_engine(PausePoint::AfterEngineLoad, &loaded.to_string())
        .await;
    set_now(&fixture, due);
    let batch = tokio::spawn({
        let runtime = runtime.clone();
        async move { runtime.after_event().await }
    });
    after_commit.until_held().await;
    after_load.until_held().await;
    while probe_facts(&runtime, done, done_group).await[0] != text("fired") {
        tokio::task::yield_now().await;
    }

    // The existing crash cut: the object resets with both units in flight.
    let reset: Result<bool, _> = runtime.control("crash", &()).await;
    assert!(reset.is_err());
    batch.abort();
    let _ = batch.await;
    drop((after_commit, after_load));

    let cold = fixture.host.cold_runtime(&fixture.caller.organization_id);
    assert_eq!(
        probe_facts(&cold, committed, committed_group).await,
        vec![text("fired"), integer(1), integer(0)],
        "the unit held after its commit kept its commit"
    );
    cold.cold_alarm().await.unwrap();
    for (item, group) in [
        (done, done_group),
        (committed, committed_group),
        (loaded, loaded_group),
    ] {
        assert_eq!(
            probe_facts(&cold, item, group).await,
            vec![text("fired"), integer(1), integer(0)],
            "every item fired exactly once"
        );
    }
    assert_eq!(alarm_ms(&cold).await, None);
    fixture.host.close().await;
}

#[tokio::test]
async fn a_dropped_alarm_is_republished_by_the_next_requests_own_event() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = now(&fixture);
    let (pending, pending_group) = (probe_id(30300), probe_id(30301));
    let (traffic, traffic_group) = (probe_id(30302), probe_id(30303));
    seed_probe(
        &runtime,
        pending,
        pending_group,
        Some(at(start, 20, 0, 0)),
        "pending",
    )
    .await;
    seed_probe(&runtime, traffic, traffic_group, None, "traffic").await;
    due_batch_at(&fixture, &runtime, at(start, 1, 0, 0)).await;
    assert_eq!(alarm_ms(&runtime).await, ms(at(start, 20, 0, 0)));
    assert!(
        runtime
            .control::<bool>("raw-drop-alarm", &())
            .await
            .unwrap()
    );
    assert_eq!(alarm_ms(&runtime).await, None, "the physical alarm is gone");
    set_now(&fixture, at(start, 1, 10, 0));

    let answer = runtime
        .request_probe(
            &fixture.caller,
            probe_request(30304, traffic, ProbeEvent::Run),
        )
        .await
        .unwrap();

    assert_eq!(answer, fired());
    assert_eq!(
        alarm_ms(&runtime).await,
        ms(at(start, 20, 0, 0)),
        "the request's own event re-published the alarm"
    );
    fixture.host.close().await;
}

#[tokio::test]
async fn a_failed_request_publication_without_an_old_alarm_is_republished_by_the_next_request() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = now(&fixture);
    let (pending, pending_group) = (probe_id(30400), probe_id(30401));
    let (first, second, traffic_group) = (probe_id(30402), probe_id(30403), probe_id(30404));
    seed_probe(
        &runtime,
        pending,
        pending_group,
        Some(at(start, 20, 0, 0)),
        "pending",
    )
    .await;
    seed_probe(&runtime, first, traffic_group, None, "first").await;
    seed_probe(&runtime, second, traffic_group, None, "second").await;
    assert_eq!(alarm_ms(&runtime).await, None, "seeding published nothing");
    assert!(
        runtime
            .control::<bool>("fail-alarm-batch", &StoreFailure::Unavailable)
            .await
            .unwrap()
    );
    set_now(&fixture, at(start, 1, 0, 0));

    let answer = runtime
        .request_probe(
            &fixture.caller,
            probe_request(30405, first, ProbeEvent::Run),
        )
        .await
        .unwrap();

    assert_eq!(answer, fired(), "the request returns its committed answer");
    assert_eq!(receipts(&runtime, 30405).await, 1);
    // C1 (R7): the request's own batch carries the alarm, so only its closing
    // publication failed; the pending work is still armed, never alarmMissing.
    assert_eq!(
        alarm_ms(&runtime).await,
        ms(at(start, 20, 0, 0)),
        "the request's own batch published the alarm before its closing pass failed"
    );
    assert_eq!(
        probe_facts(&runtime, pending, pending_group).await,
        vec![text("waiting"), integer(0), integer(0)]
    );
    set_now(&fixture, at(start, 1, 10, 0));
    let next = runtime
        .request_probe(
            &fixture.caller,
            probe_request(30406, second, ProbeEvent::Run),
        )
        .await
        .unwrap();
    assert_eq!(next, fired());
    assert_eq!(
        alarm_ms(&runtime).await,
        ms(at(start, 20, 0, 0)),
        "the next request re-published the alarm"
    );
    let rows = runtime
        .statement_host()
        .read(Statement {
            sql: "SELECT COUNT(*) FROM engine_probe_items WHERE group_id=? AND state='fired'",
            args: vec![text(traffic_group)],
        })
        .await
        .unwrap();
    assert_eq!(rows.rows, vec![vec![integer(2)]]);
    fixture.host.close().await;
}

#[tokio::test]
async fn a_rejected_physical_alarm_rolls_back_the_guarded_request_and_allows_exact_retry() {
    use central_storage::SqlValue;
    use workspace_model as m;
    use workspace_model::central_mail::{CentralMailAnswer, CentralMailResult};

    let fixture = Fixture::new_capturing_logs().await;
    let runtime = runtime(&fixture).await;
    let due = at(now(&fixture), 5, 0, 0);
    set_wake(&fixture, 30280, due).await;
    let previous_alarm = alarm_ms(&runtime).await;
    assert_eq!(previous_alarm, ms(due));
    assert!(
        runtime
            .control::<bool>("zero-next-write-alarm", &())
            .await
            .unwrap()
    );

    let failed = send_message(&fixture, 30281).await;

    assert_eq!(failed, Ok(CentralMailResult::CentralUnavailable));
    fixture
        .host
        .until_log("setAlarm() cannot be called with an alarm time <= 0")
        .await;
    assert_eq!(alarm_ms(&runtime).await, previous_alarm);
    let direct_count = "SELECT COUNT(*) FROM mail_messages WHERE message_kind='direct'";
    let projected_count = "SELECT COUNT(*) FROM engine_due_entries WHERE work_kind='direct_message' AND entry_role='item'";
    assert_eq!(count(&runtime, direct_count, vec![]).await, 0);
    assert_eq!(count(&runtime, projected_count, vec![]).await, 0);
    assert_eq!(receipts(&runtime, 30281).await, 0);

    let retry = send_message(&fixture, 30281).await.unwrap();
    assert!(matches!(
        retry,
        CentralMailResult::Done(CentralMailAnswer::Queued { .. })
    ));
    assert_eq!(count(&runtime, direct_count, vec![]).await, 1);
    assert_eq!(count(&runtime, projected_count, vec![]).await, 1);
    assert_eq!(receipts(&runtime, 30281).await, 1);
    let rows = runtime
        .read(Statement {
            sql: "SELECT answer FROM runtime_request_log WHERE request_id=?",
            args: vec![text(id::<m::RequestId>(30281))],
        })
        .await
        .unwrap();
    let [row] = rows.rows.as_slice() else {
        panic!("expected one retained answer")
    };
    let [SqlValue::Text(answer)] = row.as_slice() else {
        panic!("expected a retained answer as text")
    };
    assert_eq!(
        serde_json::from_str::<CentralMailResult>(answer).unwrap(),
        retry
    );
    assert_eq!(send_message(&fixture, 30281).await.unwrap(), retry);
    assert_eq!(count(&runtime, direct_count, vec![]).await, 1);
    assert_eq!(alarm_ms(&runtime).await, previous_alarm);
    fixture.host.close().await;
}

#[tokio::test]
async fn rejected_set_alarm_rolls_back_the_wake_due_entry_and_request_receipt() {
    use workspace_model::central_mail::{
        CentralMailAnswer, CentralMailOperation, CentralMailRequest, CentralMailResult,
    };

    let fixture = Fixture::new_capturing_logs().await;
    let runtime = runtime(&fixture).await;
    let due = at(now(&fixture), 5, 0, 0);
    let request = || CentralMailRequest {
        request_id: id(30282),
        operation: CentralMailOperation::SetWake {
            target: session(&fixture.caller),
            due_at: due,
            text: "alarm rollback".to_owned().try_into().unwrap(),
        },
    };
    let wakes = "SELECT COUNT(*) FROM automation_wakes";
    let entries = "SELECT COUNT(*) FROM engine_due_entries WHERE work_kind='wake_timer' AND entry_role='item'";
    assert_eq!(alarm_ms(&runtime).await, None);
    assert!(
        runtime
            .control::<bool>("zero-next-write-alarm", &())
            .await
            .unwrap()
    );
    let before = fixture.host.captured_logs().len();

    let failed = fixture
        .host
        .request_central(&fixture.caller, request())
        .await;

    assert_eq!(failed, Ok(CentralMailResult::CentralUnavailable));
    fixture
        .host
        .until_log_after(
            before,
            "setAlarm() cannot be called with an alarm time <= 0",
        )
        .await;
    assert_eq!(alarm_ms(&runtime).await, None);
    assert_eq!(count(&runtime, wakes, vec![]).await, 0);
    assert_eq!(count(&runtime, entries, vec![]).await, 0);
    assert_eq!(receipts(&runtime, 30282).await, 0);

    let retry = fixture
        .host
        .request_central(&fixture.caller, request())
        .await;
    assert!(matches!(
        retry,
        Ok(CentralMailResult::Done(CentralMailAnswer::WakeSet { due_at, .. })) if due_at == due
    ));
    assert_eq!(count(&runtime, wakes, vec![]).await, 1);
    assert_eq!(count(&runtime, entries, vec![]).await, 1);
    assert_eq!(receipts(&runtime, 30282).await, 1);
    assert_eq!(alarm_ms(&runtime).await, ms(due));
    fixture.host.close().await;
}

#[tokio::test]
async fn a_later_alarm_cannot_cover_an_earlier_due_entry_before_a_dropped_reply() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = now(&fixture);
    let early = at(start, 0, 40, 0);
    let late = at(start, 20, 0, 0);
    let later = probe_id(30510);
    let earlier = probe_id(30511);
    seed_probe(&runtime, later, later, Some(late), "later").await;
    runtime.after_event().await.unwrap();
    assert_eq!(alarm_ms(&runtime).await, ms(late));
    seed_probe(&runtime, earlier, earlier, Some(early), "earlier").await;
    assert!(
        runtime
            .control::<bool>("drop-reply-due-work", &())
            .await
            .unwrap()
    );
    let _: serde_json::Value = runtime
        .control(
            "engine-admin-control",
            &collaboration_central_core::EngineAdminControl::Health {},
        )
        .await
        .unwrap();
    assert_eq!(alarm_ms(&runtime).await, ms(early));
    assert_eq!(
        probe_facts(&runtime, earlier, earlier).await,
        vec![text("waiting"), integer(0), integer(0)]
    );
    set_now(&fixture, early);
    assert!(runtime.dispatch_due_alarm().await.unwrap().is_some());
    assert_eq!(
        probe_facts(&runtime, earlier, earlier).await,
        vec![text("fired"), integer(1), integer(0)]
    );
    assert_eq!(alarm_ms(&runtime).await, ms(late));
    fixture.host.close().await;
}
