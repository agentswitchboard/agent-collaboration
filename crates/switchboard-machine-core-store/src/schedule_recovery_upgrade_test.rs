use super::{
    ScheduleAttemptClaim, ScheduleAttemptStore, ScheduleRunOutcome, StartAttempt, Timestamp,
    canonical_time,
};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};

#[tokio::test]
async fn filled_upgrade_recovers_acknowledged_acceptance_only() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(crate::MACHINE_LOCAL_DATABASE);
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await
    .unwrap();
    let migrations = sqlx::migrate!("./migrations");
    sqlx::migrate::Migrator::with_migrations(
        migrations
            .iter()
            .filter(|m| m.version <= 20261228000000)
            .cloned()
            .collect(),
    )
    .run(&mut db)
    .await
    .unwrap();
    let now: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
    let accepted = ScheduleRunOutcome::TurnAccepted {
        run_session_id: None,
        accepted_at: now,
    };
    let histories = [
        vec![accepted.clone()],
        vec![accepted, ScheduleRunOutcome::finished()],
    ];
    let ids = [
        "019f0000-0000-7000-8000-000000000001",
        "019f0000-0000-7000-8000-000000000002",
    ];
    for (id, history) in ids.iter().zip(&histories) {
        sqlx::query("INSERT INTO schedule_run_attempts VALUES(?,?,?,?,0,?5,?5)")
            .bind(id)
            .bind(i64::from(StartAttempt::AT_MARK.get()))
            .bind(serde_json::to_string(history).unwrap())
            .bind(i64::try_from(history.len()).unwrap())
            .bind(canonical_time(now))
            .execute(&mut db)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO schedule_run_attempts VALUES(?,0,'not-json',0,0,?2,?2)")
        .bind("019f0000-0000-7000-8000-000000000003")
        .bind(canonical_time(now))
        .execute(&mut db)
        .await
        .unwrap();
    db.close().await.unwrap();
    let mut store = ScheduleAttemptStore::open(&path).await.unwrap();
    let flags: Vec<i64> =
        sqlx::query_scalar("SELECT recovery_pending FROM schedule_run_attempts ORDER BY run_id")
            .fetch_all(store.0.connection_mut().await.unwrap())
            .await
            .unwrap();
    assert_eq!(flags, [1, 0, 0]);
    for (id, history) in ids.iter().zip(histories) {
        assert_eq!(
            store
                .admit_and_claim(
                    &id.to_string().try_into().unwrap(),
                    StartAttempt::AT_MARK,
                    now
                )
                .await
                .unwrap(),
            ScheduleAttemptClaim::Replay(history)
        );
    }
    let rows = store.accepted_without_terminal().await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].run_id.as_str(), ids[0]);
    assert!(rows[0].acknowledged);
    assert_eq!(
        (
            &rows[0].session_id,
            &rows[0].endpoint_id,
            &rows[0].turn_id,
            rows[0].deadline_at_ms
        ),
        (&None, &None, &None, None)
    );
    store.close().await.unwrap();
}
