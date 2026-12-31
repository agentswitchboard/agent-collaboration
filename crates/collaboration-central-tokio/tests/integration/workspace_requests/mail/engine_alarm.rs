//! V5 and V6: the published alarm for each pending shape, and which failures
//! fail the event. Times are named by their wall time from the 10:00:00 start.
use super::super::{Statement, support::*};
use super::engine_probe_support::*;
use central_storage::{SqlValue, StoreFailure};
use fleet_contracts::AlarmNotPublished;
use fleet_runtime::EngineReadFault;
use router_clock::ClockNow as _;
use router_clock::RuntimeClock;
use runtime_primitives::SyncTime;
use workspace_model::central_mail::{
    CentralMailAnswer, CentralMailOperation, CentralMailRequest, CentralMailResult,
};

type Time = chrono::DateTime<chrono::Utc>;

fn at(start: Time, minutes: i64, seconds: i64) -> Time {
    start + chrono::Duration::minutes(minutes) + chrono::Duration::seconds(seconds)
}
fn ms(time: Time) -> Option<i64> {
    Some(time.timestamp_millis())
}

/// The native driver computed its deadline for the published alarm at the
/// current reading, so a later UTC move cannot make it fire on its own.
pub(super) async fn driver_settled(fixture: &Fixture, runtime: &Runtime) {
    if let Some(alarm) = alarm_ms(runtime) {
        fixture
            .clock
            .not_due_check_now(
                fixture
                    .clock
                    .wall_deadline(SyncTime::from_unix_millis(alarm)),
            )
            .await;
    }
}
pub(super) async fn due_batch_at(fixture: &Fixture, runtime: &Runtime, time: Time) {
    driver_settled(fixture, runtime).await;
    fixture.set_utc(time).await;
    runtime.after_event().await.unwrap();
    driver_settled(fixture, runtime).await;
}
async fn set_wake(fixture: &Fixture, number: u32, due: Time) -> workspace_ids::WakeId {
    let CentralMailResult::Done(CentralMailAnswer::WakeSet { wake_id, .. }) = fixture
        .host
        .request_central(
            &fixture.caller,
            CentralMailRequest {
                request_id: id(number),
                operation: CentralMailOperation::SetWake {
                    target: session(&fixture.caller),
                    due_at: due,
                    text: "engine alarm".to_owned().try_into().unwrap(),
                },
            },
        )
        .await
        .unwrap()
    else {
        panic!("wake refused")
    };
    wake_id
}
async fn fired_in_group(runtime: &Runtime, group: uuid::Uuid) -> SqlValue {
    runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT COUNT(*) FROM engine_probe_items WHERE group_id=? AND state='fired'",
            args: vec![text(group)],
        })
        .await
        .unwrap()
        .rows[0][0]
        .clone()
}
async fn source_attempt(runtime: &Runtime, kind: &str) -> Vec<Vec<SqlValue>> {
    runtime.runtime().statement_host().read(Statement {
        sql: "SELECT state,failure_count,last_failure FROM engine_work_attempts WHERE machine_kind='engine_source' AND subject_key=?",
        args: vec![text(kind)],
    }).await.unwrap().rows
}

#[tokio::test]
async fn nothing_pending_clears_the_alarm() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    let (item, group) = (probe_id(13000), probe_id(13001));
    seed_probe(&runtime, item, group, Some(at(start, 10, 0)), "pending").await;
    due_batch_at(&fixture, &runtime, at(start, 1, 0)).await;
    assert_eq!(alarm_ms(&runtime), ms(at(start, 10, 0)));

    let stop = runtime
        .request_probe(
            &fixture.caller,
            probe_request(
                13002,
                item,
                collaboration_central_core::engine_probe::ProbeEvent::Stop,
            ),
        )
        .await
        .unwrap();

    assert!(matches!(
        stop,
        collaboration_central_core::engine_probe::EngineRequestOutcome::Answer { .. }
    ));
    assert_eq!(alarm_ms(&runtime), None);
    fixture.host.close().await;
}

#[tokio::test]
async fn a_future_due_on_a_mark_is_kept() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    seed_probe(
        &runtime,
        probe_id(13010),
        probe_id(13011),
        Some(at(start, 10, 0)),
        "future",
    )
    .await;

    due_batch_at(&fixture, &runtime, at(start, 1, 0)).await;

    assert_eq!(alarm_ms(&runtime), ms(at(start, 10, 0)));
    fixture.host.close().await;
}

#[tokio::test]
async fn a_pending_due_exactly_now_publishes_the_next_mark() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    let (item, group) = (probe_id(13020), probe_id(13021));
    seed_probe(&runtime, item, group, Some(at(start, 5, 0)), "now").await;
    fixture.set_utc(at(start, 5, 0)).await;

    runtime.recompute_alarm().await.unwrap();

    assert_eq!(alarm_ms(&runtime), ms(at(start, 10, 0)));
    assert_eq!(
        probe_facts(&runtime, item, group).await,
        vec![text("waiting"), integer(0), integer(0)]
    );
    fixture.host.close().await;
}

#[tokio::test]
async fn an_old_pending_due_publishes_the_next_mark() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    seed_probe(
        &runtime,
        probe_id(13030),
        probe_id(13031),
        Some(at(start, 1, 0)),
        "old",
    )
    .await;
    fixture.set_utc(at(start, 17, 0)).await;

    runtime.recompute_alarm().await.unwrap();

    assert_eq!(alarm_ms(&runtime), ms(at(start, 20, 0)));
    fixture.host.close().await;
}

#[tokio::test]
async fn six_hundred_due_items_drain_in_consecutive_capped_passes() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    let group = probe_id(13040);
    for offset in 0..600 {
        seed_probe(
            &runtime,
            probe_id(20000 + offset),
            group,
            Some(at(start, 5, 0)),
            &format!("bulk{offset}"),
        )
        .await;
    }

    super::engine_event_support::observe_passes(
        &runtime,
        3,
        due_batch_at(&fixture, &runtime, at(start, 5, 0)),
        async |pass| {
            let expected = [250, 500, 600][pass - 1];
            assert_eq!(fired_in_group(&runtime, group).await, integer(expected));
            assert_eq!(
                alarm_ms(&runtime),
                ms(at(start, 10, 0)),
                "stored fallback throughout the drive"
            );
        },
    )
    .await;
    assert_eq!(fired_in_group(&runtime, group).await, integer(600));
    assert_eq!(alarm_ms(&runtime), None);
    fixture.host.close().await;
}

#[tokio::test]
async fn an_only_unreadable_due_publishes_the_next_mark_never_none() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    let (item, group) = (probe_id(13050), probe_id(13051));
    seed_probe(&runtime, item, group, Some(at(start, 5, 0)), "unreadable").await;
    raw(
        &runtime,
        "UPDATE engine_probe_items SET due_at='not-a-time' WHERE item_id=?",
        vec![text(item)],
    )
    .await;

    due_batch_at(&fixture, &runtime, at(start, 5, 0)).await;

    assert_eq!(alarm_ms(&runtime), ms(at(start, 10, 0)));
    assert_eq!(
        attempt(&runtime, item).await,
        vec![vec![text("failing"), integer(1), text("corrupt_row")]]
    );
    fixture.host.close().await;
}

/// One rejected due item: Failing after the first batch, Retired after the next.
async fn rejected_item(fixture: &Fixture, runtime: &Runtime, start: Time) -> uuid::Uuid {
    let (item, group) = (probe_id(13060), probe_id(13061));
    seed_probe(runtime, item, group, Some(at(start, 5, 0)), "rejected").await;
    raw(
        runtime,
        "CREATE TRIGGER probe_reject BEFORE UPDATE OF effect_count ON engine_probe_groups BEGIN SELECT RAISE(ABORT,'probe rejected'); END",
        vec![],
    )
    .await;
    due_batch_at(fixture, runtime, at(start, 5, 20)).await;
    item
}

#[tokio::test]
async fn a_failing_record_publishes_its_next_try_mark() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = fixture.clock.utc_now();

    let item = rejected_item(&fixture, &runtime, start).await;

    assert_eq!(
        attempt(&runtime, item).await,
        vec![vec![
            text("failing"),
            integer(1),
            text("statement_rejected")
        ]]
    );
    assert_eq!(
        alarm_ms(&runtime),
        ms(at(start, 10, 0)),
        "next_try_at, the next five-minute mark"
    );
    fixture.host.close().await;
}

#[tokio::test]
async fn a_retired_record_alone_clears_the_alarm() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    let item = rejected_item(&fixture, &runtime, start).await;

    due_batch_at(&fixture, &runtime, at(start, 10, 0)).await;

    assert_eq!(
        attempt(&runtime, item).await,
        vec![vec![
            text("retired"),
            integer(2),
            text("statement_rejected")
        ]]
    );
    assert_eq!(alarm_ms(&runtime), None);
    fixture.host.close().await;
}

#[tokio::test]
async fn a_request_wake_before_the_alarm_moves_it_in_its_own_transaction() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    fixture.set_utc(at(start, 1, 0)).await;
    set_wake(&fixture, 13070, at(start, 30, 0)).await;
    assert_eq!(alarm_ms(&runtime), ms(at(start, 30, 0)));
    driver_settled(&fixture, &runtime).await;
    fixture.set_utc(at(start, 1, 10)).await;
    // Existing cover needs no closing publication. A failure remains armed for
    // the first independent attempt to replace the stored alarm.
    runtime
        .runtime()
        .statement_host()
        .fail_next_alarm_batch(StoreFailure::Unavailable);

    set_wake(&fixture, 13071, at(start, 20, 0)).await;

    assert_eq!(alarm_ms(&runtime), ms(at(start, 20, 0)));
    assert_eq!(
        runtime.recompute_alarm().await,
        Err(StoreFailure::Unavailable)
    );
    assert_eq!(alarm_ms(&runtime), ms(at(start, 20, 0)));
    assert_eq!(
        runtime
            .runtime()
            .statement_host()
            .failed_alarm_publication_at(),
        Some(SyncTime::from_unix_millis(
            at(start, 1, 10).timestamp_millis()
        )),
        "the independent publication consumed exactly one failure"
    );
    fixture.host.close().await;
}

#[tokio::test]
async fn a_corrupt_due_item_fails_alone_and_the_event_succeeds() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    let (corrupt, healthy, group) = (probe_id(13080), probe_id(13081), probe_id(13082));
    seed_probe(&runtime, corrupt, group, Some(at(start, 5, 0)), "corrupt").await;
    seed_probe(&runtime, healthy, group, Some(at(start, 5, 0)), "healthy").await;
    raw(
        &runtime,
        "UPDATE engine_probe_items SET state='damaged' WHERE item_id=?",
        vec![text(corrupt)],
    )
    .await;
    fixture.set_utc(at(start, 5, 0)).await;

    let completion = runtime.after_event().await;

    assert!(completion.is_ok(), "{completion:?}");
    assert_eq!(
        probe_facts(&runtime, healthy, group).await,
        vec![text("fired"), integer(1), integer(0)]
    );
    assert_eq!(
        attempt(&runtime, corrupt).await,
        vec![vec![text("failing"), integer(1), text("corrupt_row")]]
    );
    assert_eq!(alarm_ms(&runtime), ms(at(start, 10, 0)));
    fixture.host.close().await;
}

#[tokio::test]
async fn a_failed_final_publication_fails_the_event_and_the_driver_retries_at_the_next_mark() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    let (due, later, group) = (probe_id(13090), probe_id(13091), probe_id(13092));
    seed_probe(&runtime, due, group, Some(at(start, 5, 0)), "due").await;
    seed_probe(&runtime, later, group, Some(at(start, 20, 0)), "later").await;
    assert_eq!(alarm_ms(&runtime), None, "seeding publishes nothing");
    let held_now = at(start, 5, 0) + chrono::Duration::milliseconds(500);
    fixture
        .advance_to(SyncTime::from_unix_millis(held_now.timestamp_millis()))
        .await;

    let completion = super::engine_event_support::observe_passes(
        &runtime,
        1,
        runtime.after_event(),
        async |_| {
            runtime
                .runtime()
                .statement_host()
                .fail_next_alarm_batch(StoreFailure::Unavailable);
        },
    )
    .await;

    assert_eq!(
        completion,
        Err(AlarmNotPublished {
            failure: StoreFailure::Unavailable
        })
    );
    assert_eq!(
        probe_facts(&runtime, due, group).await,
        vec![text("fired"), integer(1), integer(0)],
        "the batch's own unit committed"
    );
    assert_eq!(
        alarm_ms(&runtime),
        ms(at(start, 10, 0)),
        "the initial fallback survives"
    );
    assert_eq!(
        runtime
            .runtime()
            .statement_host()
            .failed_alarm_publication_at(),
        Some(SyncTime::from_unix_millis(held_now.timestamp_millis()))
    );
    let retry = SyncTime::from_unix_millis(at(start, 10, 0).timestamp_millis());
    fixture
        .clock
        .not_due_check_now(fixture.clock.wall_deadline(retry))
        .await;
    let callbacks = runtime.runtime().alarm_completion_count();
    fixture.advance_to(retry).await;
    runtime.runtime().until_alarm_completed(callbacks + 1).await;
    assert_eq!(alarm_ms(&runtime), ms(at(start, 20, 0)));
    assert_eq!(
        probe_facts(&runtime, due, group).await,
        vec![text("fired"), integer(1), integer(0)],
        "the physical retry did not reapply the committed work"
    );
    fixture.host.close().await;
}

#[path = "engine_alarm_direct_mail.rs"]
mod direct_mail_recovery;

#[tokio::test]
async fn a_failed_due_read_for_one_kind_still_handles_the_others() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    fixture.set_utc(at(start, 0, 40)).await;
    let wake = set_wake(&fixture, 13100, at(start, 5, 0)).await;
    let (item, group) = (probe_id(13101), probe_id(13102));
    seed_probe(&runtime, item, group, Some(at(start, 5, 0)), "unread").await;
    runtime
        .runtime()
        .statement_host()
        .inject_engine_read_fault(EngineReadFault {
            kind: "engine_probe".into(),
        });
    driver_settled(&fixture, &runtime).await;
    fixture.set_utc(at(start, 5, 0)).await;

    let completion = runtime.after_event().await.unwrap();

    assert_eq!(completion.work.wakes_fired, 1);
    let wakes = runtime
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT state FROM automation_wakes WHERE wake_id=?",
            args: vec![text(&wake)],
        })
        .await
        .unwrap();
    assert_eq!(wakes.rows, vec![vec![text("done")]]);
    assert_eq!(
        probe_facts(&runtime, item, group).await,
        vec![text("waiting"), integer(0), integer(0)],
        "the unread kind runs nothing"
    );
    assert_eq!(
        source_attempt(&runtime, "engine_probe").await,
        vec![vec![text("failing"), integer(1), text("corrupt_row")]]
    );
    assert_eq!(alarm_ms(&runtime), ms(at(start, 10, 0)));
    fixture.host.close().await;
}

#[tokio::test]
async fn an_out_of_band_wake_with_a_null_key_creates_no_dispatch_or_source_attempt() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    let cutoff = at(start, 5, 0);
    raw(
        &runtime,
        "INSERT INTO automation_wakes(wake_id,target,due_at,text,state,created_at,updated_at) VALUES (NULL, 'target', ?, 'wake', 'active', ?, ?)",
        vec![
            text(cutoff.to_rfc3339()),
            text(start.to_rfc3339()),
            text(start.to_rfc3339()),
        ],
    )
    .await;
    fixture.set_utc(cutoff).await;
    let completion = runtime.after_event().await.unwrap();
    assert_eq!(completion.work.wakes_fired, 0);
    assert!(source_attempt(&runtime, "wake_timer").await.is_empty());
    fixture.host.close().await;
}

#[tokio::test]
async fn failed_replacement_of_a_fired_alarm_precedes_all_units() {
    let fixture = Fixture::new().await;
    let runtime = runtime(&fixture).await;
    let start = fixture.clock.utc_now();
    let (item, group) = (probe_id(13190), probe_id(13191));
    seed_probe(&runtime, item, group, Some(start), "fallback first").await;
    runtime
        .runtime()
        .statement_host()
        .fail_next_alarm_batch(StoreFailure::Unavailable);
    let before = runtime.runtime().due_batch_starts();
    assert_eq!(
        runtime.after_event().await,
        Err(AlarmNotPublished {
            failure: StoreFailure::Unavailable
        })
    );
    assert_eq!(runtime.runtime().due_batch_starts(), before);
    assert_eq!(
        probe_facts(&runtime, item, group).await,
        vec![text("waiting"), integer(0), integer(0)]
    );
    runtime.after_event().await.unwrap();
    assert_eq!(
        probe_facts(&runtime, item, group).await,
        vec![text("fired"), integer(1), integer(0)]
    );
    fixture.host.close().await;
}
