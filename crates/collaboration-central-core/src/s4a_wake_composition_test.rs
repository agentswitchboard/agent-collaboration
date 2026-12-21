//! A rejected S4a due unit is charged to its own subject only while its due row still stands
//! for the occurrence that failed.
use super::*;
use central_engine_test_support::sqlite::{database, key};
use serde_json::json;
use sqlx::{Sqlite, SqliteConnection};
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use workspace_model::s4a_wake_wire::{WakeActor, WakeAnswer, WakeResult};

struct Lent<'a>(&'a mut SqliteConnection);

impl CentralTransaction for Lent<'_> {
    type Database = Sqlite;
    fn executor(&mut self) -> impl sqlx::Executor<'_, Database = Sqlite> {
        &mut *self.0
    }
    fn rows_affected(result: sqlx::sqlite::SqliteQueryResult) -> u64 {
        result.rows_affected()
    }
}

/// UUIDv7s counting up, as a host's injected source would mint them.
struct CountingIds(AtomicU64);
impl IdSource for CountingIds {
    fn new_id(&self) -> uuid::Uuid {
        let next = u128::from(self.0.fetch_add(1, Ordering::Relaxed));
        uuid::Uuid::from_u128(0x019f_0000_0000_7000_8000_0000_0002_0000 | next)
    }
}

/// The injected clock, held at one time the test sets.
struct HeldClock(AtomicI64);
impl Clock for HeldClock {
    fn now(&self) -> fleet_runtime_ports::SyncTime {
        fleet_runtime_ports::SyncTime::from_unix_millis(self.0.load(Ordering::SeqCst))
    }
}

fn held_at(time: EngineTime) -> Arc<HeldClock> {
    Arc::new(HeldClock(AtomicI64::new(time.timestamp_millis())))
}

const MACHINE: &str = "01890f2e-7b4c-7cc0-98c4-0000000000aa";

fn at(minutes: i64) -> EngineTime {
    "2026-12-02T10:00:00Z".parse::<EngineTime>().unwrap() + chrono::Duration::minutes(minutes)
}

/// A store with a live "target" session and a damaged S4a wake due at 10:05.
async fn damaged_wake(ids: &Arc<dyn IdSource>) -> (SqliteConnection, WakeId) {
    let (mut connection, wake_id) = wake_store(ids).await;
    sqlx::query("UPDATE automation_wakes SET timing_rule='{\"kind\":\"damaged\"}' WHERE wake_id=?")
        .bind(wake_id.as_str())
        .execute(&mut connection)
        .await
        .unwrap();
    (connection, wake_id)
}

/// A store with a live "target" session and an S4a wake due every five minutes from 10:05.
async fn wake_store(ids: &Arc<dyn IdSource>) -> (SqliteConnection, WakeId) {
    let mut connection = database(&sqlx::migrate!(
        "../fleet-storage-schema/migrations/central"
    ))
    .await;
    let stamp = "2026-12-02T09:00:00.000Z";
    let central = "019bc1c0-0000-7000-8000-000000000001";
    sqlx::query("INSERT INTO directory_workspaces (workspace_id,name,state,created_at,updated_at) VALUES ('019f0000-0000-7000-8000-00000000d001','Workspace','active',?1,?1)")
        .bind(stamp).execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) VALUES (?1,'session',?2,?2)")
        .bind(central).bind(stamp).execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO actor_machine_sessions (central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) VALUES (?1,?2,?3,'target',?2,?3,'target',1,'019f0000-0000-7000-8000-00000000d001','codex','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','unconfirmed','active',?4,?4,?4)")
        .bind(central).bind(MACHINE).bind(key(9)).bind(stamp).execute(&mut connection).await.unwrap();
    let caller = fleet_wakes::proven_caller(&WakeActor::Session {
        session: serde_json::from_value(json!({"machineId": MACHINE, "sessionId": "creator"}))
            .unwrap(),
    });
    let send = serde_json::from_value(json!({
        "kind": "send", "operationId": "019f0000-0000-7000-8000-000000000a01",
        "target": {"machineId": MACHINE, "sessionId": "target"},
        "timing": {"kind": "interval", "seconds": 300},
        "expiry": {"kind": "at", "at": "2026-12-02T11:00:00Z"},
        "text": "check the build", "deliveryMode": "queue", "onExisting": "refuse",
    }))
    .unwrap();
    let mut engine_ids = EngineIds(ids.as_ref());
    let reply = S4aWakeService::in_transaction(&mut Lent(&mut connection))
        .execute(
            &caller,
            send,
            &mut Context {
                now: at(0),
                ids: &mut engine_ids,
            },
            |_, _| {
                Box::pin(async {
                    Ok(fleet_identity_protocol::SessionRecipientStanding::Live {
                        session_id: "019bc1c0-0000-7000-8000-000000000001".parse().unwrap(),
                    })
                })
            },
        )
        .await
        .unwrap();
    let WakeResult::Answered(WakeAnswer::Created { wake_id, .. }) = reply.result else {
        panic!("expected a created wake, got {reply:?}");
    };
    (connection, wake_id)
}

async fn reject(
    connection: &mut SqliteConnection,
    wake_id: &WakeId,
    ids: &Arc<dyn IdSource>,
) -> Box<RejectedS4aDue> {
    let work = S4aDueWork {
        kind: S4aDueKind::Wake,
        key: InstanceKey(wake_id.as_str().to_owned()),
        occurrence: at(5),
        clock: held_at(at(5)),
        ids: ids.clone(),
    };
    match work.apply(&mut Lent(connection), &|_| true).await {
        Err(S4aDueRollback::Rejected(rejected)) => rejected,
        Ok(_) | Err(S4aDueRollback::Failed(_)) => panic!("a damaged wake must be rejected"),
    }
}

async fn move_due_row(connection: &mut SqliteConnection, wake_id: &WakeId, to: EngineTime) {
    sqlx::query("UPDATE engine_due_entries SET occurrence_ms=?1, base_due_ms=?1, effective_due_ms=?1 WHERE work_kind='s4a_wake' AND subject_key=?2")
        .bind(to.timestamp_millis())
        .bind(wake_id.as_str())
        .execute(connection)
        .await
        .unwrap();
}

async fn attempts(connection: &mut SqliteConnection) -> i64 {
    sqlx::query_scalar("SELECT COUNT(*) FROM engine_work_attempts WHERE machine_kind='s4a_wake'")
        .fetch_one(connection)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_rejection_is_charged_only_while_its_due_row_still_stands_for_that_occurrence() {
    // Arrange: a damaged wake rejected at 10:05, whose due row is then rescheduled to 10:10.
    let ids: Arc<dyn IdSource> = Arc::new(CountingIds(AtomicU64::new(1)));
    let (mut connection, wake_id) = damaged_wake(&ids).await;
    let moved_away = reject(&mut connection, &wake_id, &ids).await;
    move_due_row(&mut connection, &wake_id, at(10)).await;

    // Act: the moved rejection is charged; then the row stands for 10:05 again and a fresh
    // rejection is charged.
    let skipped = moved_away.charge(&mut Lent(&mut connection)).await.unwrap();
    let after_skip = attempts(&mut connection).await;
    move_due_row(&mut connection, &wake_id, at(5)).await;
    let standing = reject(&mut connection, &wake_id, &ids).await;
    let charged = standing.charge(&mut Lent(&mut connection)).await.unwrap();

    // Assert: the rescheduled row is new work and carries no failure; the standing one does.
    assert!(skipped.is_none());
    assert_eq!(after_skip, 0);
    assert!(charged.is_some());
    assert_eq!(attempts(&mut connection).await, 1);
}

#[tokio::test]
async fn a_due_unit_acts_on_the_time_read_inside_its_transaction_not_when_dispatched() {
    // Arrange: the wake's 10:05 row is dispatched while the clock reads 10:04 (a row read a
    // minute early), and the host's write lock is only taken once the clock reads 10:05.
    let ids: Arc<dyn IdSource> = Arc::new(CountingIds(AtomicU64::new(1)));
    let (mut connection, wake_id) = wake_store(&ids).await;
    sqlx::query("PRAGMA foreign_keys = OFF")
        .execute(&mut connection)
        .await
        .unwrap();
    let clock = held_at(at(4));
    let work = S4aDueWork {
        kind: S4aDueKind::Wake,
        key: InstanceKey(wake_id.as_str().to_owned()),
        occurrence: at(5),
        clock: clock.clone(),
        ids: ids.clone(),
    };
    clock.0.store(at(5).timestamp_millis(), Ordering::SeqCst);

    // Act
    let applied = work.apply(&mut Lent(&mut connection), &|_| true).await;

    // Assert: the unit saw 10:05 and fired; frozen at 10:04 it would have found the row early.
    let Ok(applied) = applied else {
        panic!("the wake must apply");
    };
    assert!(applied.fired);
}
