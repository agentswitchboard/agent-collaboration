//! What SQLite itself holds the S4a store to: one slot per session whatever the JSON
//! spelling, a failed late write that takes the whole transaction back, two connections that
//! cannot both take a slot or both move one wake, and list pages read as index range seeks.
use super::*;
use crate::s4a_test_fixtures::{every, request, until};
use crate::s4a_wake_rules::admit_wake;
use sqlx::{Connection, Row};

/// The wake row copied under a new id with its target JSON respelled (a space after each
/// comma), then the normalized target columns: `$machine` and `$session` as SQL expressions.
macro_rules! copied_row {
    ($machine:literal, $session:literal, $central:literal) => {
        concat!(
            "INSERT INTO automation_wakes(wake_id,target,due_at,text,state,created_at,updated_at,",
            "wake_kind,created_by,delivery_mode,generation_guard,timing_rule,expires_at,next_due_at,",
            "first_fire_json,delivery_link_json,finished_reason,latest_change_id,target_machine_id,",
            "target_session_id,target_central_session_id,created_by_key) SELECT ?1,replace(target,',',', '),due_at,text,state,",
            "created_at,updated_at,wake_kind,created_by,delivery_mode,generation_guard,timing_rule,",
            "expires_at,next_due_at,first_fire_json,delivery_link_json,finished_reason,",
            "latest_change_id,",
            $machine,
            ",",
            $session,
            ",",
            $central,
            ",created_by_key FROM automation_wakes WHERE wake_id=?2"
        )
    };
}

#[tokio::test]
async fn a_respelled_target_cannot_take_a_second_slot_or_pass_the_decoder() {
    // Arrange
    let mut connection = store().await;
    register(&mut connection, "target", 1).await;
    let mut ids = Ids(0);
    let creator = as_session("creator");
    let held = created_wake(
        run(
            &mut connection,
            &mut ids,
            &creator,
            send(1, "target", "a"),
            at(0),
        )
        .await,
    );

    // Act: the same session under another spelling of its JSON.
    let second = sqlx::query(copied_row!(
        "target_machine_id",
        "target_session_id",
        "target_central_session_id"
    ))
    .bind(op_id(80))
    .bind(held.as_str())
    .execute(&mut connection)
    .await;
    let elsewhere = sqlx::query(copied_row!("target_machine_id", "'elsewhere'", "NULL"))
        .bind(op_id(81))
        .bind(held.as_str())
        .execute(&mut connection)
        .await;

    // Assert: the slot is keyed on the identity, never on the spelling.
    let refused = second.unwrap_err().to_string();
    assert!(refused.contains("UNIQUE"), "{refused}");
    elsewhere.unwrap();
    let mut tx = lent(&mut connection);
    let mut repository = WakeRepository { tx: &mut tx };
    let respelled = repository.wake(&op_id(81).parse().unwrap()).await;
    assert!(
        matches!(respelled, Err(StoreFailure::Corrupt { .. })),
        "{respelled:?}"
    );
    sqlx::query("UPDATE automation_wakes SET target=replace(target,',',', ') WHERE wake_id=?")
        .bind(held.as_str())
        .execute(&mut connection)
        .await
        .unwrap();
    let mut tx = lent(&mut connection);
    let shown = S4aWakeService::in_transaction(&mut tx)
        .execute_fixture(
            &creator,
            operation(json!({"kind": "show", "wakeId": held})),
            &mut Context {
                now: at(1),
                ids: &mut ids,
            },
        )
        .await;
    assert!(
        matches!(shown, Err(StoreFailure::Corrupt { .. })),
        "{shown:?}"
    );
}

#[tokio::test]
async fn a_late_write_that_fails_takes_the_earlier_wake_change_back_with_the_transaction() {
    // Arrange: every receipt insert fails, after the wake update and event have been written.
    let mut connection = store().await;
    register(&mut connection, "target", 1).await;
    let mut ids = Ids(0);
    let creator = as_session("creator");
    let wake_id = created_wake(
        run(
            &mut connection,
            &mut ids,
            &creator,
            send(1, "target", "a"),
            at(0),
        )
        .await,
    );
    sqlx::query("CREATE TRIGGER refuse_receipts BEFORE INSERT ON automation_operation_receipts BEGIN SELECT RAISE(ABORT,'late write refused'); END")
        .execute(&mut connection).await.unwrap();
    let state_sql = "SELECT state FROM automation_wakes WHERE wake_id=?";

    // Act
    let mut transaction = connection.begin_with("BEGIN IMMEDIATE").await.unwrap();
    let mut tx = lent(&mut transaction);
    let paused = S4aWakeService::in_transaction(&mut tx)
        .execute_fixture(
            &creator,
            operation(json!({"kind": "pause", "operationId": op_id(2), "wakeId": wake_id})),
            &mut Context {
                now: at(1),
                ids: &mut ids,
            },
        )
        .await;
    let inside: String = sqlx::query_scalar(state_sql)
        .bind(wake_id.as_str())
        .fetch_one(&mut *transaction)
        .await
        .unwrap();
    transaction.rollback().await.unwrap();

    // Assert: the update had been written inside the transaction, and is gone with it.
    assert!(
        matches!(paused, Err(StoreFailure::Unavailable)),
        "{paused:?}"
    );
    assert_eq!(inside, "paused");
    let after: String = sqlx::query_scalar(state_sql)
        .bind(wake_id.as_str())
        .fetch_one(&mut connection)
        .await
        .unwrap();
    assert_eq!(after, "active");
    assert_eq!(
        count(&mut connection, "SELECT COUNT(*) FROM automation_events").await,
        1
    );
    assert_eq!(
        count(
            &mut connection,
            "SELECT COUNT(*) FROM automation_operation_receipts"
        )
        .await,
        1
    );
}

/// A directory this test alone created, removed with everything in it when the test ends,
/// whether it passes or unwinds.
struct FixtureDirectory(std::path::PathBuf);

impl FixtureDirectory {
    /// Claims the first free name: `create_dir` fails on a name that exists, so no other run
    /// (concurrent or left over) can share it.
    fn claim(prefix: &str) -> Self {
        let base = std::env::temp_dir();
        let mut attempt = 0_u64;
        loop {
            let path = base.join(format!("{prefix}-{}-{attempt}", std::process::id()));
            match std::fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => attempt += 1,
                Err(error) => panic!("cannot create the fixture directory: {error}"),
            }
        }
    }
}

impl Drop for FixtureDirectory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[tokio::test]
async fn two_connections_cannot_both_take_a_slot_or_both_move_one_wake() {
    // Arrange: two connections to one database file in a directory of this test's own.
    let directory = FixtureDirectory::claim("s4a-wake-contention");
    let options = sqlx::sqlite::SqliteConnectOptions::new()
        .filename(directory.0.join("central.sqlite"))
        .create_if_missing(true);
    let mut first = sqlx::SqliteConnection::connect_with(&options)
        .await
        .unwrap();
    let mut second = sqlx::SqliteConnection::connect_with(&options)
        .await
        .unwrap();
    sqlx::migrate!("../fleet-storage-schema/migrations/central")
        .run(&mut first)
        .await
        .unwrap();
    sqlx::query("INSERT INTO signin_organization_identity VALUES (?,'statement',0,0)")
        .bind(central_engine_test_support::sqlite::key(1))
        .execute(&mut first)
        .await
        .unwrap();
    register(&mut first, "target", 1).await;
    let mut ids = Ids(0);
    let creator = as_session("creator");
    let racing = admit_wake(
        request(
            as_session("other"),
            every(300),
            until("2026-12-02T11:00:00Z"),
        ),
        None,
        &mut Context {
            now: at(0),
            ids: &mut Ids(500),
        },
    )
    .unwrap();
    let racing = WakeRecord {
        wake: racing.wake,
        target_central_session_id: Some("019bc1c0-0000-7000-8000-000000000001".parse().unwrap()),
        latest_change_id: op_id(90).parse().unwrap(),
        updated_at: at(0),
    };
    let target_central = racing.target_central_session_id.as_ref().unwrap();
    let mut tx = lent(&mut second);
    let seen_empty = WakeRepository { tx: &mut tx }
        .slot_holder(target_central)
        .await
        .unwrap();

    // Act: the first connection takes the slot after the second saw it free.
    let held = created_wake(
        run(
            &mut first,
            &mut ids,
            &creator,
            send(1, "target", "a"),
            at(0),
        )
        .await,
    );
    let mut tx = lent(&mut second);
    let taken = WakeRepository { tx: &mut tx }.insert_wake(&racing).await;
    let mut tx = lent(&mut second);
    let stale = WakeRepository { tx: &mut tx }
        .wake(&held)
        .await
        .unwrap()
        .unwrap();
    answer(
        run(
            &mut first,
            &mut ids,
            &creator,
            operation(json!({"kind": "pause", "operationId": op_id(2), "wakeId": held})),
            at(1),
        )
        .await,
    );
    let mut moved = stale.clone();
    moved.wake.state = WakeState::Cancelled;
    moved.wake.next_due_at = None;
    moved.latest_change_id = op_id(91).parse().unwrap();
    let mut tx = lent(&mut second);
    let raced = WakeRepository { tx: &mut tx }
        .update_wake(&stale, &moved)
        .await;

    // Assert
    assert_eq!(seen_empty, None);
    assert!(matches!(taken, Err(StoreFailure::Unavailable)), "{taken:?}");
    assert!(matches!(raced, Err(StoreFailure::Unavailable)), "{raced:?}");
    let mut tx = lent(&mut first);
    let kept = WakeRepository { tx: &mut tx }
        .wake(&held)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        kept.wake.state,
        WakeState::Paused,
        "only the first connection's change stands"
    );
    assert_eq!(
        count(
            &mut first,
            "SELECT COUNT(*) FROM automation_wakes WHERE wake_kind='s4a'"
        )
        .await,
        1
    );
    first.close().await.unwrap();
    second.close().await.unwrap();
    drop(directory);
}

#[tokio::test]
async fn a_wake_end_finer_than_a_millisecond_is_refused_and_a_whole_one_round_trips() {
    // Arrange: a one-shot due at 10:05, ending a moment after its due time.
    let mut connection = store().await;
    register(&mut connection, "target", 1).await;
    let mut ids = Ids(0);
    let creator = as_session("creator");
    let ending = |id: u16, end: &str| {
        operation(json!({
            "kind": "send", "operationId": op_id(id), "target": target("target"),
            "timing": {"kind": "at", "at": "2026-12-02T10:05:00Z"},
            "expiry": {"kind": "at", "at": end},
            "text": "check", "deliveryMode": "queue", "onExisting": "refuse",
        }))
    };

    // Act
    let finer = run(
        &mut connection,
        &mut ids,
        &creator,
        ending(1, "2026-12-02T10:05:00.000500Z"),
        at(0),
    )
    .await;
    let whole = run(
        &mut connection,
        &mut ids,
        &creator,
        ending(2, "2026-12-02T10:05:00.001Z"),
        at(0),
    )
    .await;

    // Assert: the finer end would have been cut onto the due time itself on storage.
    let WakeResult::Failed(error) = &finer.result else {
        panic!("expected a refusal, got {finer:?}");
    };
    assert_eq!(error.code, WakeErrorCode::InvalidField);
    assert_eq!(
        error.class,
        workspace_model::s4a_wake_wire::WakeErrorClass::InvalidRequest {
            field: workspace_model::s4a_wake_wire::WakeFieldName::ExpiryAt
        }
    );
    let wake_id = created_wake(whole);
    let WakeAnswer::Shown { wake, .. } = answer(
        run(
            &mut connection,
            &mut ids,
            &creator,
            operation(json!({"kind": "show", "wakeId": wake_id})),
            at(1),
        )
        .await,
    ) else {
        panic!("expected shown");
    };
    let due: EngineTime = "2026-12-02T10:05:00Z".parse().unwrap();
    let end: EngineTime = "2026-12-02T10:05:00.001Z".parse().unwrap();
    assert_eq!((wake.next_due_at, wake.expires_at), (Some(due), end));
    assert_eq!(
        count(
            &mut connection,
            "SELECT COUNT(*) FROM automation_wakes WHERE wake_kind='s4a'"
        )
        .await,
        1
    );
}

async fn plan(
    connection: &mut SqliteConnection,
    explain: &'static str,
    binds: &[Option<&str>],
) -> String {
    let mut query = sqlx::query(explain);
    for bind in binds {
        query = query.bind(*bind);
    }
    let rows = query.fetch_all(connection).await.unwrap();
    rows.iter()
        .map(|row| row.get::<String, _>("detail"))
        .collect::<Vec<_>>()
        .join("; ")
}

#[tokio::test]
async fn both_list_pages_are_read_as_index_range_seeks_from_the_cursor() {
    // Arrange
    let mut connection = store().await;

    // Act
    let wakes = plan(
        &mut connection,
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("queries/s4a_list_wakes.sql")
        ),
        &[Some(""), None, None, None, None, None, None, Some("51")],
    )
    .await;
    let deliveries = plan(
        &mut connection,
        concat!(
            "EXPLAIN QUERY PLAN ",
            include_str!("queries/s4a_list_deliveries.sql")
        ),
        &[
            Some("019f0000-0000-7000-8000-000000000001"),
            Some(""),
            Some("51"),
        ],
    )
    .await;

    // Assert
    assert!(
        wakes.contains("USING INDEX s4a_wakes_by_id (wake_id>?)"),
        "{wakes}"
    );
    assert!(
        deliveries.contains("USING INDEX wake_deliveries_by_wake (wake_id=? AND delivery_id>?)"),
        "{deliveries}"
    );
}
