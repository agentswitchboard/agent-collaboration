//! O2 on the native host: one damaged notice window fails alone under its own
//! `notice_window` record while another recipient's window fires in the same
//! pass. The damaged window retires at 60 days, stops waking Central, stays
//! visible to health, and comes back by retry or goes by discard, without ever
//! holding another recipient's notices.
// Test-only module: clippy's test allowances (clippy.toml) apply to its helpers.
#![cfg(test)]
use super::engine_admin_support::*;
use super::support::text;
use central_storage::SqlValue;
use serde_json::json;
use workspace_model as m;

pub(super) const WINDOW: &str = "notice_window";

#[derive(Clone, Copy, Debug)]
enum Damage {
    DueAt,
    OffCadence,
    Recipient,
    NoItems,
    /// The window's Engine due entry holds an occurrence past the portable range.
    DueIndex,
}

impl Damage {
    fn column(self) -> &'static str {
        match self {
            Self::DueAt | Self::OffCadence => "mail_notification_windows.due_at",
            Self::Recipient => "mail_notification_windows.recipient_actor",
            Self::NoItems => "mail_notification_window_items",
            Self::DueIndex => "occurrence_ms",
        }
    }
}

/// Recipient A's damaged window and recipient B's healthy one, due together.
pub(super) struct TwoRecipients {
    pub(super) thread: m::ThreadId,
    pub(super) a: m::ActorIdentityId,
    pub(super) b: m::ActorIdentityId,
    pub(super) window_a: String,
    pub(super) due: Time,
}

pub(super) async fn window_of(
    engine: &EngineOrg,
    actor: &m::ActorIdentityId,
) -> Option<(String, Time)> {
    let rows = engine
        .rows(
            "SELECT window_id,due_at FROM mail_notification_windows WHERE recipient_actor=?",
            vec![text(actor)],
        )
        .await;
    rows.first().map(|row| match row.as_slice() {
        [SqlValue::Text(window), SqlValue::Text(due)] => (window.clone(), due.parse().unwrap()),
        other => panic!("window shape: {other:?}"),
    })
}

/// Recipients A and B each with a window, both due in the same pass, undamaged.
pub(super) async fn due_pair(engine: &EngineOrg) -> TwoRecipients {
    let thread = engine.thread().await;
    let a = engine.observer_session(&thread, "o2-recipient-a").await;
    let b = engine.observer_session(&thread, "o2-recipient-b").await;
    engine.post(&thread).await;
    let (window_a, due) = window_of(engine, &a).await.unwrap();
    let (_, due_b) = window_of(engine, &b).await.unwrap();
    assert_eq!(due, due_b, "both windows are due in the same pass");
    TwoRecipients {
        thread,
        a,
        b,
        window_a,
        due,
    }
}

async fn two_recipients(engine: &EngineOrg, damage: Damage) -> TwoRecipients {
    let pair = due_pair(engine).await;
    let window_a = &pair.window_a;
    let due = pair.due;
    match damage {
        Damage::DueAt => {
            engine
                .raw(
                    "UPDATE mail_notification_windows SET due_at='not-a-timestamp' WHERE window_id=?",
                    vec![text(window_a)],
                )
                .await;
        }
        Damage::OffCadence => {
            engine
                .raw(
                    "UPDATE mail_notification_windows SET due_at=? WHERE window_id=?",
                    vec![stamp(due - minutes(5)), text(window_a)],
                )
                .await;
        }
        Damage::Recipient => {
            engine
                .raw(
                    "UPDATE mail_notification_windows SET recipient_actor='not-an-actor' WHERE window_id=?",
                    vec![text(window_a)],
                )
                .await;
        }
        Damage::NoItems => {
            engine
                .raw(
                    "DELETE FROM mail_notification_window_items WHERE window_id=?",
                    vec![text(window_a)],
                )
                .await;
        }
        Damage::DueIndex => {
            // One past the largest portable integer, which no bind can carry.
            engine
                .raw(
                    "UPDATE engine_due_entries SET occurrence_ms=9007199254740992 WHERE work_kind='notice_window' AND subject_key=?",
                    vec![text(window_a)],
                )
                .await;
        }
    }
    pair
}

pub(super) async fn notices(engine: &EngineOrg, recipient: &m::ActorIdentityId) -> i64 {
    engine
        .count(
            "SELECT COUNT(*) FROM mail_messages WHERE message_kind='notice' AND recipient_actor=?",
            vec![text(recipient)],
        )
        .await
}

/// (window rows, item rows, due entries) still held for one window.
pub(super) async fn window_footprint(engine: &EngineOrg, window: &str) -> [i64; 3] {
    let rows = engine
        .rows(
            "SELECT (SELECT COUNT(*) FROM mail_notification_windows WHERE window_id=?1),(SELECT COUNT(*) FROM mail_notification_window_items WHERE window_id=?1),(SELECT COUNT(*) FROM engine_due_entries WHERE work_kind='notice_window' AND subject_key=?1)",
            vec![text(window)],
        )
        .await;
    rows[0]
        .iter()
        .map(|cell| match cell {
            SqlValue::Integer(count) => count.get(),
            other => panic!("count: {other:?}"),
        })
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
}

/// Passes at A's retry marks until 60 days after its first failure retire it;
/// `failures` is A's failure count before these passes.
async fn retire_window_a(engine: &EngineOrg, pair: &TwoRecipients, failures: i64) {
    for (at, state, count) in [
        (
            pair.due + chrono::Duration::days(60) - minutes(5),
            "failing",
            failures + 1,
        ),
        (
            pair.due + chrono::Duration::days(60),
            "retired",
            failures + 2,
        ),
    ] {
        engine.set(at).await;
        engine.after_event().await;
        assert_eq!(
            engine.record(WINDOW, &pair.window_a).await[0][..2],
            [text(state), integer(count)]
        );
    }
}

/// The first pass at the shared due time: A fails, B fires.
async fn first_pass(engine: &EngineOrg, pair: &TwoRecipients) {
    engine.set(pair.due).await;
    engine.after_event().await;
    assert_eq!(
        engine.record(WINDOW, &pair.window_a).await[0][..2],
        [text("failing"), integer(1)]
    );
    assert_eq!(notices(engine, &pair.b).await, 1);
}

#[tokio::test]
async fn one_damaged_window_fails_alone_while_another_recipient_fires_in_the_same_pass() {
    for damage in [
        Damage::DueAt,
        Damage::OffCadence,
        Damage::Recipient,
        Damage::NoItems,
        Damage::DueIndex,
    ] {
        let engine = EngineOrg::new().await;
        let pair = two_recipients(&engine, damage).await;
        let footprint = window_footprint(&engine, &pair.window_a).await;

        engine.set(pair.due).await;
        engine.after_event().await;

        let records = engine
            .rows(
                "SELECT subject_key,state,failure_count,last_failure,last_failure_detail FROM engine_work_attempts WHERE machine_kind='notice_window'",
                vec![],
            )
            .await;
        assert_eq!(
            records.len(),
            1,
            "{damage:?}: only A is charged: {records:?}"
        );
        assert_eq!(
            records[0][..4],
            [
                text(&pair.window_a),
                text("failing"),
                integer(1),
                text("corrupt_row")
            ],
            "{damage:?}"
        );
        assert!(
            matches!(&records[0][4], SqlValue::Text(detail) if detail.contains(damage.column())),
            "{damage:?}: {:?}",
            records[0][4]
        );
        assert_eq!(
            window_footprint(&engine, &pair.window_a).await,
            footprint,
            "{damage:?}: A's window is left untouched"
        );
        assert_eq!(notices(&engine, &pair.a).await, 0, "{damage:?}");
        assert_eq!(
            notices(&engine, &pair.b).await,
            1,
            "{damage:?}: B's notice fires in the same pass"
        );
        assert!(
            window_of(&engine, &pair.b).await.is_none(),
            "{damage:?}: B's window is spent"
        );
        engine.close().await;
    }
}

#[tokio::test]
async fn a_damaged_window_retires_alone_stays_visible_and_comes_back_by_retry() {
    let engine = EngineOrg::new().await;
    let pair = two_recipients(&engine, Damage::DueAt).await;
    first_pass(&engine, &pair).await;

    // B's next healthy window fires while A keeps failing on its own record.
    engine.post(&pair.thread).await;
    let (_, due_b) = window_of(&engine, &pair.b).await.unwrap();
    engine.set(due_b).await;
    engine.after_event().await;
    assert_eq!(notices(&engine, &pair.b).await, 2);
    assert_eq!(
        engine.record(WINDOW, &pair.window_a).await[0][..2],
        [text("failing"), integer(2)]
    );
    assert_eq!(notices(&engine, &pair.a).await, 0);

    retire_window_a(&engine, &pair, 2).await;

    // Retired: its due entry no longer wakes Central and no pass runs it.
    assert_eq!(
        engine
            .rows(
                "SELECT effective_due_ms FROM engine_due_entries WHERE work_kind='notice_window' AND subject_key=?",
                vec![text(&pair.window_a)],
            )
            .await,
        [[SqlValue::Null]]
    );
    let stopped = engine.invocations().await.windows;
    let mut last = pair.due + chrono::Duration::days(60);
    for step in 1..=3 {
        last = pair.due + chrono::Duration::days(60) + minutes(5 * step);
        engine.set(last).await;
        engine.after_event().await;
    }
    assert_eq!(engine.invocations().await.windows, stopped, "never run");
    let health = engine.health().await;
    assert_eq!(kind_health(&health, WINDOW)["retired"], 1);
    let page = engine.retired(None, 100).await;
    assert!(
        page["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["kind"] == WINDOW && item["subjectKey"] == pair.window_a.as_str()),
        "{page}"
    );

    // Repaired and retried, A's own window runs once and delivers.
    engine
        .raw(
            "UPDATE mail_notification_windows SET due_at=? WHERE window_id=?",
            vec![stamp(pair.due), text(&pair.window_a)],
        )
        .await;
    let attempt = engine.attempt_id(WINDOW, &pair.window_a).await;
    assert_eq!(
        engine.retry(&attempt).await,
        json!({"result":"engineRetried"})
    );
    assert!(engine.record(WINDOW, &pair.window_a).await.is_empty());
    let alarm = engine
        .alarm_ms()
        .await
        .expect("the retry re-arms the alarm");
    assert_eq!(
        alarm,
        (last + chrono::Duration::seconds(30)).timestamp_millis(),
        "P4 floor after the last batch"
    );
    engine
        .set(chrono::DateTime::from_timestamp_millis(alarm).unwrap())
        .await;
    engine.after_event().await;
    assert_eq!(notices(&engine, &pair.a).await, 1);
    assert_eq!(window_footprint(&engine, &pair.window_a).await, [0, 0, 0]);
    assert!(engine.record(WINDOW, &pair.window_a).await.is_empty());
    assert_eq!(notices(&engine, &pair.b).await, 2, "B is never repeated");
    engine.close().await;
}

#[tokio::test]
async fn discarding_a_retired_window_drops_only_that_window() {
    let engine = EngineOrg::new().await;
    let pair = two_recipients(&engine, Damage::Recipient).await;
    first_pass(&engine, &pair).await;
    retire_window_a(&engine, &pair, 1).await;
    let attempt = engine.attempt_id(WINDOW, &pair.window_a).await;

    assert_eq!(
        engine.discard(&attempt).await,
        json!({"result":"engineDiscarded"})
    );

    assert_eq!(window_footprint(&engine, &pair.window_a).await, [0, 0, 0]);
    assert!(engine.record(WINDOW, &pair.window_a).await.is_empty());
    assert_eq!(
        notices(&engine, &pair.a).await,
        0,
        "the stuck notice is dropped"
    );
    assert_eq!(notices(&engine, &pair.b).await, 1, "B is untouched");
    assert_eq!(
        engine
            .count(
                "SELECT COUNT(*) FROM engine_work_attempts WHERE machine_kind='notice_window'",
                vec![],
            )
            .await,
        0
    );
    assert_eq!(
        engine.discard(&attempt).await,
        refused("notFound"),
        "the record went with the window"
    );
    engine.close().await;
}

/// The notice source's own record, which an unreadable due entry must never charge.
pub(super) async fn source_record(engine: &EngineOrg) -> Vec<Vec<SqlValue>> {
    engine.record("engine_source", WINDOW).await
}

/// B's next window, after a post, fires at its due time.
pub(super) async fn fire_next_b(engine: &EngineOrg, pair: &TwoRecipients) {
    engine.post(&pair.thread).await;
    let (_, due_b) = window_of(engine, &pair.b).await.unwrap();
    engine.set(due_b).await;
    engine.after_event().await;
}

#[tokio::test]
async fn an_unreadable_due_entry_fails_its_window_alone_and_never_starves_another() {
    let engine = EngineOrg::new().await;
    let pair = two_recipients(&engine, Damage::DueIndex).await;

    // One pass: A's unreadable due entry charges A's own record and B fires.
    first_pass(&engine, &pair).await;
    assert!(
        source_record(&engine).await.is_empty(),
        "the source is never charged"
    );

    // B keeps firing while A keeps failing on its own record.
    fire_next_b(&engine, &pair).await;
    assert_eq!(notices(&engine, &pair.b).await, 2);
    assert_eq!(
        engine.record(WINDOW, &pair.window_a).await[0][..2],
        [text("failing"), integer(2)]
    );

    // B's third window fires in the passes that retire A. (Posts are made first:
    // the fixture's machine cannot write after the 60-day jump.)
    engine.post(&pair.thread).await;
    retire_window_a(&engine, &pair, 2).await;
    assert_eq!(notices(&engine, &pair.b).await, 3);
    assert_eq!(
        engine
            .rows(
                "SELECT effective_due_ms FROM engine_due_entries WHERE work_kind='notice_window' AND subject_key=?",
                vec![text(&pair.window_a)],
            )
            .await,
        [[SqlValue::Null]],
        "a retired entry no longer wakes Central or reaches discovery"
    );

    // Passes after A retired never run it again.
    let stopped = engine.record(WINDOW, &pair.window_a).await;
    let windows = engine.invocations().await.windows;
    for step in 1..=3 {
        engine
            .set(pair.due + chrono::Duration::days(60) + minutes(5 * step))
            .await;
        engine.after_event().await;
    }
    assert_eq!(engine.record(WINDOW, &pair.window_a).await, stopped);
    assert_eq!(
        engine.invocations().await.windows,
        windows,
        "A never runs again"
    );
    assert_eq!(notices(&engine, &pair.a).await, 0);
    assert!(source_record(&engine).await.is_empty());
    engine.close().await;
}

#[tokio::test]
async fn a_failure_reported_after_its_window_was_removed_leaves_no_record() {
    let engine = EngineOrg::new().await;
    let pair = two_recipients(&engine, Damage::Recipient).await;
    let runtime = engine.runtime().await;
    let points = runtime.runtime().pause_points();
    let mut held = points.hold_engine(
        fleet_runtime::PausePoint::BeforeEngineFailureWrite,
        &pair.window_a,
    );
    // A drain removes A's window, its items and its due entry after A failed and
    // before that failure is written.
    let remove = async {
        held.until_held().await;
        for sql in [
            "DELETE FROM mail_notification_window_items WHERE window_id=?",
            "DELETE FROM engine_due_entries WHERE work_kind='notice_window' AND subject_key=?",
            "DELETE FROM mail_notification_windows WHERE window_id=?",
        ] {
            engine.raw(sql, vec![text(&pair.window_a)]).await;
        }
        held.release();
    };

    engine.set(pair.due).await;
    tokio::join!(engine.after_event(), remove);

    assert_eq!(
        engine
            .count(
                "SELECT COUNT(*) FROM engine_work_attempts WHERE machine_kind='notice_window'",
                vec![],
            )
            .await,
        0,
        "no record outlives its window"
    );
    assert_eq!(window_footprint(&engine, &pair.window_a).await, [0, 0, 0]);
    assert_eq!(notices(&engine, &pair.b).await, 1, "B still fired");
    engine.close().await;
}

#[tokio::test]
async fn an_unrelated_drain_leaves_an_empty_damaged_window_and_its_record() {
    let engine = EngineOrg::new().await;
    let pair = two_recipients(&engine, Damage::NoItems).await;
    first_pass(&engine, &pair).await;
    let footprint = window_footprint(&engine, &pair.window_a).await;
    let record = engine.record(WINDOW, &pair.window_a).await;
    assert_eq!(
        footprint,
        [1, 0, 1],
        "A's window is empty and still scheduled"
    );

    // A drain that cancels nothing: C joins another thread and gets a window.
    let other = engine.thread().await;
    let c = engine.observer_session(&other, "o2-recipient-c").await;
    engine.post(&other).await;
    assert!(window_of(&engine, &c).await.is_some());
    assert_eq!(window_footprint(&engine, &pair.window_a).await, footprint);
    assert_eq!(engine.record(WINDOW, &pair.window_a).await, record);

    // A drain that cancels only C's notices removes C's emptied window alone.
    engine.leave(&other, "o2-recipient-c").await;
    assert!(
        window_of(&engine, &c).await.is_none(),
        "C's emptied window goes"
    );
    assert_eq!(window_footprint(&engine, &pair.window_a).await, footprint);
    assert_eq!(engine.record(WINDOW, &pair.window_a).await, record);
    engine.close().await;
}

#[tokio::test]
async fn retiming_a_missing_item_window_past_its_retry_never_erases_its_failure_history() {
    // Regression guard: a failing window whose items are missing (`Damage::NoItems`) must still
    // fail validation at its active Engine retry mark even if `mail_notification_windows.due_at`
    // is pushed past that retry (e.g., by a cadence change), preserving its `engine_work_attempts`
    // failure count and 60-day retirement clock.
    let engine = EngineOrg::new().await;
    let pair = two_recipients(&engine, Damage::NoItems).await;
    first_pass(&engine, &pair).await;
    let first_record = engine.record(WINDOW, &pair.window_a).await;
    assert_eq!(first_record[0][..2], [text("failing"), integer(1)]);

    // Simulate a cadence-valid retime (+30m aligns on the default 15-minute cadence grid so
    // header validation passes) pushing the window's `due_at` past the active 5-minute retry mark.
    let future_due = pair.due + minutes(30);
    engine
        .raw(
            "UPDATE mail_notification_windows SET due_at=? WHERE window_id=?",
            vec![stamp(future_due), text(&pair.window_a)],
        )
        .await;

    // Advance to the active 5-minute retry mark (well before `future_due`).
    engine.set(pair.due + minutes(5)).await;
    engine.after_event().await;

    let after_retry = engine
        .rows(
            "SELECT state,failure_count,last_failure,last_failure_detail FROM engine_work_attempts WHERE machine_kind=? AND subject_key=?",
            vec![text(WINDOW), text(&pair.window_a)],
        )
        .await;
    assert_eq!(
        after_retry,
        [[
            text("failing"),
            integer(2),
            text("corrupt_row"),
            text("mail_notification_window_items"),
        ]],
        "missing-item corruption must keep accruing failure history on the item defect instead of clearing the attempt"
    );
    assert_eq!(notices(&engine, &pair.a).await, 0);
    engine.close().await;
}
