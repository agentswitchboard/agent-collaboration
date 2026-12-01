//! Exercises alarm retention and clearing through the owning host.
use super::super::support::*;
use super::engine_event_support::*;
use super::engine_probe_support::*;
use central_storage::{
    AlarmPublication, AlarmUpdate, BatchOutcome, EngineAlarmPlan, StatementBatch,
};

use workspace_model::central_mail::{
    CentralMailAnswer, CentralMailOperation, CentralMailRequest, CentralMailResult,
};

async fn request(
    fixture: &Fixture,
    number: u32,
    operation: CentralMailOperation,
) -> CentralMailResult {
    let caller = fresh_auth(&fixture.host, &fixture.caller);
    fixture
        .host
        .request_central(
            &caller,
            CentralMailRequest {
                request_id: id(number),
                operation,
            },
        )
        .await
        .unwrap()
}

/// The fired wakes' 24-hour delivery expiry (wakes/DEL-02) keeps due work
/// after the last capped wake is cancelled, so the alarm moves to it.
#[tokio::test]
async fn cancelling_the_last_capped_wake_leaves_the_fired_wakes_expiry_alarm() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = now(&fixture);
    let mark = at(start, 5, 0, 0);
    let continuation = at(start, 5, 30, 0);
    let mut wakes = Vec::new();
    for number in 47800..48051 {
        wakes.push(set_wake(&fixture, number, mark).await);
    }
    let tail = wakes
        .into_iter()
        .max_by(|left, right| left.as_str().cmp(right.as_str()))
        .unwrap();
    let wake_due_rows = "SELECT COUNT(*) FROM engine_due_entries WHERE work_kind='wake_timer' AND entry_role='item'";
    let wake_messages = "SELECT COUNT(*) FROM mail_messages WHERE message_kind='wake'";

    assert_eq!(alarm_ms(&runtime).await, ms(mark));
    set_now(&fixture, mark);
    let completion = runtime
        .dispatch_due_alarm()
        .await
        .unwrap()
        .expect("the first mark dispatches the real callback");
    assert_eq!(completion.wakes_fired, 250);
    assert_eq!(count(&runtime, wake_messages, vec![]).await, 250);
    assert_eq!(count(&runtime, wake_due_rows, vec![]).await, 1);
    assert_eq!(wake_state(&runtime, &tail).await, text("active"));
    assert_eq!(alarm_ms(&runtime).await, ms(continuation));

    // Explicit Clear takes effect even while the capped wake and its overflow indication remain.
    let clear = runtime
        .statement_host()
        .run_batch(StatementBatch {
            statements: vec![],
            alarm: AlarmUpdate::Engine(EngineAlarmPlan::Clear),
        })
        .await
        .unwrap();
    let alarm_after_clear = alarm_ms(&runtime).await;
    let rearm = runtime
        .statement_host()
        .run_batch(StatementBatch {
            statements: vec![],
            alarm: AlarmUpdate::Engine(EngineAlarmPlan::Recompute),
        })
        .await
        .unwrap();
    assert_eq!(
        rearm,
        BatchOutcome::Applied {
            rows_affected: vec![],
            publication: AlarmPublication::Set {
                unix_millis: continuation.timestamp_millis(),
            },
        }
    );
    assert_eq!(alarm_ms(&runtime).await, ms(continuation));

    assert_eq!(
        request(
            &fixture,
            48052,
            CentralMailOperation::CancelWake {
                wake_id: tail.clone(),
            },
        )
        .await,
        CentralMailResult::Done(CentralMailAnswer::WakeCancelled {
            wake_id: tail.clone(),
        }),
    );

    assert_eq!(wake_state(&runtime, &tail).await, text("disabled"));
    assert_eq!(count(&runtime, wake_due_rows, vec![]).await, 0);
    assert_eq!(count(&runtime, wake_messages, vec![]).await, 250);
    let expiry_due_rows = "SELECT COUNT(*) FROM engine_due_entries WHERE work_kind='system_message_expiry' AND entry_role='item'";
    assert_eq!(count(&runtime, expiry_due_rows, vec![]).await, 250);
    // The capped batch's spacing still holds while the fired wakes' expiries
    // are due; the explicit Clear removed the alarm regardless.
    assert_eq!(
        (alarm_ms(&runtime).await, alarm_after_clear, clear),
        (
            ms(continuation),
            None,
            BatchOutcome::Applied {
                rows_affected: vec![],
                publication: AlarmPublication::Cleared,
            },
        ),
    );

    // The continuation callback finds nothing due, and the alarm moves to the
    // fired wakes' delivery expiry, 24 hours after they fired at the mark.
    set_now(&fixture, continuation);
    let continued = runtime
        .dispatch_due_alarm()
        .await
        .unwrap()
        .expect("the retained continuation dispatches");
    assert_eq!(continued.wakes_fired, 0);
    assert_eq!(count(&runtime, wake_messages, vec![]).await, 250);
    assert_eq!(
        alarm_ms(&runtime).await,
        ms(mark + chrono::Duration::hours(24))
    );
    fixture.host.close().await;
}
