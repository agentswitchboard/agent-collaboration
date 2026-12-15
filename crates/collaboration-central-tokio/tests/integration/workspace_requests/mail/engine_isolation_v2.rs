//! V2 checks 1-4 on the native host: for wakes and automations, each corrupt
//! subject next to a healthy due one fails alone (count 1, next try the next
//! mark), retires on the next pass and is never visited again.
use super::super::engine_evidence::{
    assert_fixture_attempt_ids_are_uuid_v7, witness_fixture_attempt_ids,
};
use super::super::engine_v2_support::*;
use super::super::support::*;
use router_clock::RuntimeClock;

struct Corrupt {
    kind: &'static str,
    key: String,
    column: &'static str,
    table_row: &'static str,
}

async fn subject_row(runtime: &Runtime, corrupt: &Corrupt) -> Vec<Vec<central_storage::SqlValue>> {
    rows(runtime, corrupt.table_row, vec![text(&corrupt.key)]).await
}

#[tokio::test]
async fn each_corrupt_timer_fails_alone_retires_on_the_next_pass_and_is_never_visited_again() {
    let observations = EngineObservations::default();
    let _capture = observations.install();
    let fixture = Fixture::new().await;
    witness_fixture_attempt_ids(&fixture).await;
    let runtime = runtime(&fixture).await;
    let first_mark = next_mark(fixture.clock.utc_now());
    let second_mark = first_mark + minutes(5);

    let healthy_wake = set_wake(&fixture, 4000, first_mark, "healthy wake").await;
    let healthy_automation = set_automation_at(&fixture, 4001, first_mark, "healthy").await;
    let wake_row = "SELECT * FROM automation_wakes WHERE wake_id=?";
    let automation_row = "SELECT * FROM automation_schedules WHERE automation_id=?";
    let corrupt = [
        Corrupt {
            kind: "wake_timer",
            key: set_wake(&fixture, 4002, first_mark, "bad target").await,
            column: "automation_wakes.target",
            table_row: wake_row,
        },
        Corrupt {
            kind: "wake_timer",
            key: set_wake(&fixture, 4003, first_mark, "bad due").await,
            column: "automation_wakes.due_at",
            table_row: wake_row,
        },
        Corrupt {
            kind: "wake_timer",
            key: set_wake(&fixture, 4004, first_mark, "bad state").await,
            column: "automation_wakes.state",
            table_row: wake_row,
        },
        Corrupt {
            kind: "automation_timer",
            key: set_automation_at(&fixture, 4005, first_mark, "bad timing").await,
            column: "automation_schedules.timing_rule",
            table_row: automation_row,
        },
    ];
    raw(
        &runtime,
        "UPDATE automation_wakes SET target='not-json' WHERE wake_id=?",
        vec![text(&corrupt[0].key)],
    )
    .await;
    raw(
        &runtime,
        "UPDATE automation_wakes SET due_at='not-a-time' WHERE wake_id=?",
        vec![text(&corrupt[1].key)],
    )
    .await;
    raw(
        &runtime,
        "UPDATE automation_wakes SET state='damaged' WHERE wake_id=?",
        vec![text(&corrupt[2].key)],
    )
    .await;
    raw(
        &runtime,
        "UPDATE automation_schedules SET timing_rule='not-json' WHERE automation_id=?",
        vec![text(&corrupt[3].key)],
    )
    .await;

    // Pass 1 at the first mark.
    fixture.set_utc(first_mark).await;
    runtime.after_event().await.unwrap();

    assert_eq!(
        wake_messages(&runtime, &healthy_wake).await,
        1,
        "healthy wake fires once"
    );
    assert_eq!(
        automation_messages(&runtime, &healthy_automation).await,
        1,
        "healthy automation fires once"
    );
    for subject in &corrupt {
        let found = record(&runtime, subject.kind, &subject.key).await;
        assert_eq!(found.len(), 1, "{}: one record", subject.column);
        assert_eq!(
            &found[0][..4],
            &[
                text("failing"),
                integer(1),
                stamp(second_mark),
                text("corrupt_row")
            ],
            "{}",
            subject.column
        );
        assert!(
            matches!(&found[0][4], central_storage::SqlValue::Text(detail) if detail.contains(subject.column)),
            "{}: detail names the column: {:?}",
            subject.column,
            found[0][4]
        );
        let observed = observations.for_key(&subject.key);
        assert_eq!(observed.len(), 1, "{}: one observation", subject.column);
        assert_eq!(
            (
                observed[0].kind.as_str(),
                observed[0].class.as_str(),
                observed[0].count,
                observed[0].retired
            ),
            (subject.kind, "corrupt_row", 1, false)
        );
    }
    assert_eq!(
        alarm_ms(&runtime),
        Some(second_mark.timestamp_millis()),
        "alarm is the next mark"
    );
    let messages_after_first = all_messages(&runtime).await;

    // Pass 2 at the next mark: every record retires at count 2, nothing new is sent.
    fixture.set_utc(second_mark).await;
    runtime.after_event().await.unwrap();

    for subject in &corrupt {
        let found = record(&runtime, subject.kind, &subject.key).await;
        assert_eq!(
            &found[0][..2],
            &[text("retired"), integer(2)],
            "{}",
            subject.column
        );
        assert_eq!(
            found[0][2],
            central_storage::SqlValue::Null,
            "a retired record has no next try"
        );
        let observed = observations.for_key(&subject.key);
        assert_eq!(
            observed.len(),
            2,
            "{}: the retirement is observed",
            subject.column
        );
        assert_eq!((observed[1].count, observed[1].retired), (2, true));
    }
    assert_eq!(
        all_messages(&runtime).await,
        messages_after_first,
        "no new messages"
    );
    assert_eq!(
        alarm_ms(&runtime),
        Some((first_mark + chrono::Duration::hours(24)).timestamp_millis()),
        "only the healthy wake's 24-hour delivery expiry is pending"
    );

    // An hour of marks: no Due reaches a retired subject.
    let mut before = Vec::new();
    for subject in &corrupt {
        before.push((
            subject_row(&runtime, subject).await,
            whole_record(&runtime, subject.kind, &subject.key).await,
        ));
    }
    let observed_before = observations.failures().len();
    for step in 1..=12 {
        fixture.set_utc(second_mark + minutes(5 * step)).await;
        runtime.after_event().await.unwrap();
    }
    for (subject, (row, stored)) in corrupt.iter().zip(before) {
        assert_eq!(
            subject_row(&runtime, subject).await,
            row,
            "{}: row unchanged",
            subject.column
        );
        assert_eq!(
            whole_record(&runtime, subject.kind, &subject.key).await,
            stored,
            "{}: record unchanged",
            subject.column
        );
    }
    assert_eq!(
        observations.failures().len(),
        observed_before,
        "no further failure observed"
    );
    assert_eq!(all_messages(&runtime).await, messages_after_first);
    assert_fixture_attempt_ids_are_uuid_v7(
        &fixture,
        "each_corrupt_timer_fails_alone_retires_on_the_next_pass_and_is_never_visited_again",
        &[],
    )
    .await;
    fixture.host.close().await;
}

async fn queued_wake_message(runtime: &Runtime, wake: &str) -> String {
    let messages = rows(
        runtime,
        "SELECT message_id FROM mail_messages WHERE message_kind='wake'
         AND json_extract(body,'$.wakeId')=? AND state='queued'",
        vec![text(wake)],
    )
    .await;
    let [message] = messages.as_slice() else {
        panic!("expected one queued wake for {wake}: {messages:?}")
    };
    let [central_storage::SqlValue::Text(id)] = message.as_slice() else {
        panic!("invalid message id")
    };
    id.clone()
}

async fn assert_isolated_attempts(
    runtime: &Runtime,
    corrupt: &[(&str, String)],
    retry: Option<Time>,
) {
    use central_storage::SqlValue::Null;
    assert_eq!(count(runtime,
        "SELECT COUNT(*) FROM engine_work_attempts WHERE machine_kind='engine_source'
         AND subject_key IN ('wake_timer','automation_timer','direct_message','system_message_expiry')",
        vec![],
    ).await, 0);
    for (kind, key) in corrupt {
        let attempts = rows(
            runtime,
            "SELECT a.state, a.failure_count, a.next_try_at, a.last_failure, d.effective_due_ms
             FROM engine_work_attempts a JOIN engine_due_entries d
               ON d.work_kind=a.machine_kind AND d.entry_role='item' AND d.subject_key=a.subject_key
             WHERE a.machine_kind=? AND a.subject_key=?",
            vec![text(kind), text(key)],
        )
        .await;
        let expected = match retry {
            Some(mark) => vec![
                text("failing"),
                integer(1),
                stamp(mark),
                text("corrupt_row"),
                integer(mark.timestamp_millis()),
            ],
            None => vec![text("retired"), integer(2), Null, text("corrupt_row"), Null],
        };
        assert_eq!(attempts, [expected], "{kind}/{key}");
    }
}

#[tokio::test]
async fn unreadable_due_entries_in_mail_and_timer_concurrent_kinds_fail_alone_and_retire() {
    use super::direct_receipt_sequences::queue_direct;
    let observations = EngineObservations::default();
    let _capture = observations.install();
    let mut fixture = Fixture::new().await;
    witness_fixture_attempt_ids(&fixture).await;
    let runtime = runtime(&fixture).await;
    let _alarm_driver = runtime
        .runtime()
        .pause_points()
        .hold_engine(fleet_runtime::PausePoint::BeforeDriveGuard, "driver");

    // The two undelivered wake messages expire on the same mark as the other three pairs.
    let seed_mark = next_mark(fixture.clock.utc_now());
    let first = set_wake(&fixture, 4100, seed_mark, "first expiry").await;
    let second = set_wake(&fixture, 4101, seed_mark, "second expiry").await;
    fixture.set_utc(seed_mark).await;
    runtime.after_event().await.unwrap();
    let healthy_expiry = queued_wake_message(&runtime, &first).await;
    let corrupt_expiry = queued_wake_message(&runtime, &second).await;

    let expiry_mark = seed_mark + chrono::Duration::hours(24);
    let create_at = expiry_mark - minutes(15);
    let retry_mark = expiry_mark + minutes(5);
    fixture.set_utc(create_at).await;
    fixture.refresh_caller().await;
    let healthy_wake = set_wake(&fixture, 4102, expiry_mark, "healthy wake").await;
    let corrupt_wake = set_wake(&fixture, 4103, expiry_mark, "damaged wake").await;
    let healthy_auto = set_automation_at(&fixture, 4104, expiry_mark, "healthy automation").await;
    let corrupt_auto = set_automation_at(&fixture, 4105, expiry_mark, "damaged automation").await;
    let healthy_dm = queue_direct(&fixture, create_at, 4106).await;
    let corrupt_dm = queue_direct(&fixture, create_at, 4107).await;
    let corrupt = [
        ("wake_timer", corrupt_wake),
        ("automation_timer", corrupt_auto),
        ("direct_message", corrupt_dm.to_string()),
        ("system_message_expiry", corrupt_expiry),
    ];
    for (kind, key) in &corrupt {
        raw(
            &runtime,
            "UPDATE engine_due_entries SET occurrence_ms=9223372036855
             WHERE work_kind=? AND entry_role='item' AND subject_key=?",
            vec![text(kind), text(key)],
        )
        .await;
    }

    fixture.set_utc(expiry_mark).await;
    runtime.after_event().await.unwrap();
    assert_isolated_attempts(&runtime, &corrupt, Some(retry_mark)).await;
    assert_eq!(wake_messages(&runtime, &healthy_wake).await, 1);
    assert_eq!(automation_messages(&runtime, &healthy_auto).await, 1);
    assert_eq!(
        rows(
            &runtime,
            "SELECT state, deadline_settled_at IS NOT NULL,
                (SELECT COUNT(*) FROM mail_messages WHERE message_kind='deliveryOutcome'
                 AND json_extract(body,'$.messageId')=direct.message_id
                 AND json_extract(body,'$.outcome.kind')='deliveryNotConfirmed')
         FROM mail_messages direct WHERE message_id=?",
            vec![text(healthy_dm)],
        )
        .await,
        [vec![text("queued"), integer(1), integer(1)]]
    );
    assert_eq!(
        rows(
            &runtime,
            "SELECT state FROM mail_messages WHERE message_id=?",
            vec![text(healthy_expiry)]
        )
        .await,
        [vec![text("cancelled")]]
    );
    for (kind, key) in &corrupt {
        let observed = observations.for_key(key);
        assert_eq!(observed.len(), 1, "{kind}/{key}");
        let failure = &observed[0];
        assert_eq!(
            (
                failure.kind.as_str(),
                failure.class.as_str(),
                failure.count,
                failure.retired
            ),
            (*kind, "corrupt_row", 1, false)
        );
    }
    assert!(
        observations
            .failures()
            .iter()
            .all(|event| event.kind != "engine_source")
    );

    fixture.set_utc(retry_mark).await;
    runtime.after_event().await.unwrap();
    assert_isolated_attempts(&runtime, &corrupt, None).await;
    assert_fixture_attempt_ids_are_uuid_v7(
        &fixture,
        "unreadable_due_entries_in_mail_and_timer_concurrent_kinds_fail_alone_and_retire",
        &[],
    )
    .await;
    drop(_alarm_driver);
    fixture.host.close().await;
}
