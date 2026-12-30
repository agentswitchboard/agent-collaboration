#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::{
    ACCEPTED_WITHOUT_TERMINAL, PendingScheduleAttempt, SCHEDULE_ATTEMPT_RETENTION,
    ScheduleAttemptClaim, ScheduleAttemptStore, ScheduleAttemptStoreError, ScheduleOutcomeWrite,
    ScheduleRunId, ScheduleRunOutcome, StartAttempt, TimeDelta, Timestamp, canonical_time,
};
use sqlx::Row as _;

fn run() -> ScheduleRunId {
    "019f0000-0000-7000-8000-000000000001"
        .to_owned()
        .try_into()
        .unwrap()
}

#[tokio::test]
async fn recovery_seeks_only_accepted_attempts_across_terminal_history() {
    let mut costs = Vec::new();
    for terminal_count in [100_u32, 5000] {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(crate::MACHINE_LOCAL_DATABASE);
        let mut store = ScheduleAttemptStore::open(&path).await.unwrap();
        let now: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
        let accepted = ScheduleRunOutcome::TurnAccepted {
            run_session_id: None,
            accepted_at: now,
        };
        let finished = ScheduleRunOutcome::finished();
        let terminal = serde_json::to_string(&[&accepted, &finished]).unwrap();
        let seeded = sqlx::query(
            "WITH RECURSIVE ids(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM ids WHERE i<?1)
             INSERT INTO schedule_run_attempts
               (run_id, attempt, outcomes_json, acknowledged_count, pending_delivery, created_at, updated_at)
             SELECT printf('019f0000-0000-7000-8001-%012x',i), 0, ?2, 2, 0, ?3, ?3 FROM ids",
        )
        .bind(i64::from(terminal_count))
        .bind(terminal)
        .bind(canonical_time(now))
        .execute(store.0.connection_mut().await.unwrap())
        .await
        .unwrap();
        assert_eq!(seeded.rows_affected(), u64::from(terminal_count));

        let ids = [
            run(),
            "019f0000-0000-7000-8000-000000000002"
                .to_owned()
                .try_into()
                .unwrap(),
        ];
        let attempt = StartAttempt::AT_MARK;
        for id in &ids {
            store.admit_and_claim(id, attempt, now).await.unwrap();
            store
                .record_outcome(id, attempt, &accepted, now)
                .await
                .unwrap();
        }
        store
            .mark_acknowledged(&ids[0], attempt, 1, now)
            .await
            .unwrap();

        let explain = format!("EXPLAIN QUERY PLAN {ACCEPTED_WITHOUT_TERMINAL}");
        let plan = sqlx::query(sqlx::AssertSqlSafe(explain))
            .fetch_all(store.0.connection_mut().await.unwrap())
            .await
            .unwrap();
        let details: Vec<_> = plan
            .iter()
            .map(|row| row.get::<&str, _>("detail"))
            .collect();
        eprintln!("recovery with {terminal_count} terminal rows: {details:?}");
        assert!(
            details.iter().any(|line| line.contains(
                "SEARCH schedule_run_attempts USING INDEX schedule_run_attempts_recovery_pending"
            )),
            "{details:?}"
        );
        assert!(
            !details
                .iter()
                .any(|line| line.contains("SCAN schedule_run_attempts")),
            "{details:?}"
        );

        let (rows, steps) = crate::sqlite_steps::count_sqlite_steps(
            &mut store,
            async |store| store.0.connection_mut().await,
            ScheduleAttemptStore::accepted_without_terminal,
        )
        .await
        .unwrap();
        let rows = rows.unwrap();
        assert_eq!(rows.len(), 2);
        for (index, id) in ids.iter().enumerate() {
            assert!(rows.iter().any(|row| row.run_id == *id
                && row.attempt == attempt
                && row.accepted_at == now
                && row.acknowledged == (index == 0)));
        }
        costs.push(steps);

        for id in &ids {
            store
                .record_outcome(id, attempt, &finished, now)
                .await
                .unwrap();
        }
        let remaining: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM schedule_run_attempts WHERE recovery_pending = 1",
        )
        .fetch_one(store.0.connection_mut().await.unwrap())
        .await
        .unwrap();
        assert_eq!(remaining, 0);
        store.close().await.unwrap();
    }
    eprintln!("recovery VM steps with 100/5000 terminal rows: {costs:?}");
    assert!(
        costs[0] > 0 && costs[1] > 0 && costs[1] < 2 * costs[0],
        "{costs:?}"
    );
}

#[tokio::test]
async fn an_accepted_claim_and_terminal_outcome_survive_reopen_and_prune_on_day_sixty() {
    let root = tempfile::tempdir().unwrap();
    let database = root.path().join(crate::MACHINE_LOCAL_DATABASE);
    let mut store = ScheduleAttemptStore::open(&database).await.unwrap();
    let now = "2030-01-01T12:00:00Z".parse().unwrap();
    let id = run();
    let attempt = StartAttempt::AT_MARK;
    assert_eq!(
        store.admit_and_claim(&id, attempt, now).await.unwrap(),
        ScheduleAttemptClaim::Execute
    );
    let outcomes = [
        ScheduleRunOutcome::TurnAccepted {
            run_session_id: None,
            accepted_at: now,
        },
        ScheduleRunOutcome::finished(),
    ];
    for (index, outcome) in outcomes.iter().enumerate() {
        assert_eq!(
            store
                .record_outcome(&id, attempt, outcome, now)
                .await
                .unwrap(),
            ScheduleOutcomeWrite::Recorded { count: index + 1 }
        );
        assert_eq!(
            store
                .record_outcome(&id, attempt, outcome, now)
                .await
                .unwrap(),
            ScheduleOutcomeWrite::Duplicate
        );
    }
    assert_eq!(
        store.unacknowledged(10, None).await.unwrap().items,
        vec![PendingScheduleAttempt {
            run_id: id.clone(),
            attempt,
            acknowledged_count: 0,
            outcomes: outcomes.to_vec(),
        }]
    );
    store.mark_acknowledged(&id, attempt, 1, now).await.unwrap();
    store.close().await.unwrap();

    let mut store = ScheduleAttemptStore::open(&database).await.unwrap();
    assert_eq!(
        store.unacknowledged(10, None).await.unwrap().items,
        vec![PendingScheduleAttempt {
            run_id: id.clone(),
            attempt,
            acknowledged_count: 1,
            outcomes: vec![ScheduleRunOutcome::finished()],
        }]
    );
    store.mark_acknowledged(&id, attempt, 2, now).await.unwrap();
    assert_eq!(store.unacknowledged(10, None).await.unwrap().items, vec![]);
    assert_eq!(
        store.admit_and_claim(&id, attempt, now).await.unwrap(),
        ScheduleAttemptClaim::Replay(outcomes.to_vec())
    );
    assert_eq!(
        store
            .admit_and_claim(&id, StartAttempt::LAST, now)
            .await
            .unwrap(),
        ScheduleAttemptClaim::Replay(outcomes.to_vec())
    );
    let deadline = now + SCHEDULE_ATTEMPT_RETENTION;
    assert_eq!(
        store
            .prune(deadline - TimeDelta::nanoseconds(1))
            .await
            .unwrap(),
        0
    );
    assert_eq!(store.prune(deadline).await.unwrap(), 1);
    assert_eq!(
        store.admit_and_claim(&id, attempt, deadline).await.unwrap(),
        ScheduleAttemptClaim::Execute,
        "the pruned claim is gone"
    );
    store.close().await.unwrap();
}

#[tokio::test]
async fn empty_claims_survive_restart_and_impossible_reports_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(crate::MACHINE_LOCAL_DATABASE);
    let now = "2030-01-01T12:00:00Z".parse().unwrap();
    let mut store = ScheduleAttemptStore::open(&path).await.unwrap();
    let id = run();
    assert_eq!(
        store
            .admit_and_claim(&id, StartAttempt::AT_MARK, now)
            .await
            .unwrap(),
        ScheduleAttemptClaim::Execute
    );
    store.close().await.unwrap();
    let mut store = ScheduleAttemptStore::open(&path).await.unwrap();
    assert_eq!(
        store
            .admit_and_claim(&id, StartAttempt::AT_MARK, now)
            .await
            .unwrap(),
        ScheduleAttemptClaim::Replay(vec![])
    );
    assert!(matches!(
        store
            .record_outcome(
                &id,
                StartAttempt::AT_MARK,
                &ScheduleRunOutcome::finished(),
                now
            )
            .await,
        Err(ScheduleAttemptStoreError::InvalidOutcome)
    ));
    assert_eq!(
        store
            .admit_and_claim(&id, StartAttempt::LAST, now)
            .await
            .unwrap(),
        ScheduleAttemptClaim::Execute
    );
    assert_eq!(
        store
            .admit_and_claim(&id, StartAttempt::AT_MARK, now)
            .await
            .unwrap(),
        ScheduleAttemptClaim::Replay(vec![])
    );
}

#[tokio::test]
async fn pending_scan_isolates_corrupt_rows_and_paginates_past_failing_pages() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join(crate::MACHINE_LOCAL_DATABASE);
    let base: Timestamp = "2030-01-01T12:00:00Z".parse().unwrap();
    let mut store = ScheduleAttemptStore::open(&path).await.unwrap();
    // Insert malformed-JSON, wrong-type attempt, BLOB run_id, and invalid-UTF-8 TEXT key rows.
    sqlx::query(
        "INSERT INTO schedule_run_attempts(run_id, attempt, outcomes_json, acknowledged_count, pending_delivery, created_at, updated_at)
         VALUES
           ('not-a-uuid', 0, 'not-json', 0, 1, '2029-12-30T00:00:00.000000000Z', '2029-12-30T00:00:00.000000000Z'),
           ('wrong-type-row', 'not-an-integer', '[]', 0, 1, '2029-12-31T00:00:00.000000000Z', '2029-12-31T00:00:00.000000000Z'),
           (X'deadbeef', 0, '[]', 0, 1, '2030-01-01T12:00:01.000000000Z', '2030-01-01T12:00:01.000000000Z'),
           (CAST(X'ff' AS TEXT), 0, '[]', 0, 1, '2030-01-01T12:00:01.000000000Z', '2030-01-01T12:00:01.000000000Z')",
    )
    .execute(store.0.connection_mut().await.unwrap())
    .await
    .unwrap();
    let mut ids = Vec::new();
    for ordinal in 1_u16..=33 {
        let id: ScheduleRunId = format!("019f0000-0000-7000-8000-00000000{ordinal:04x}")
            .try_into()
            .unwrap();
        let at = base + TimeDelta::seconds(i64::from(ordinal));
        store
            .admit_and_claim(&id, StartAttempt::AT_MARK, at)
            .await
            .unwrap();
        store
            .record_outcome(
                &id,
                StartAttempt::AT_MARK,
                &ScheduleRunOutcome::TurnAccepted {
                    run_session_id: None,
                    accepted_at: at,
                },
                at,
            )
            .await
            .unwrap();
        ids.push(id);
    }

    // Even with limit = 1, rowid cursor walks past BLOB, invalid-UTF-8 TEXT, and wrong-type rows.
    let mut single_cursor = None;
    let mut seen = Vec::new();
    for _ in 0..45 {
        let page = store
            .unacknowledged(1, single_cursor.as_ref())
            .await
            .unwrap();
        seen.extend(page.items.into_iter().map(|item| item.run_id));
        single_cursor = page.next_cursor;
        if single_cursor.is_none() {
            break;
        }
    }
    assert_eq!(seen, ids);

    let first = store.unacknowledged(32, None).await.unwrap();
    // Page 1 contains all 4 damaged rows (skipped) + first 28 healthy rows, and returns a cursor.
    assert_eq!(first.items.len(), 28);
    assert_eq!(first.items[0].run_id, ids[0]);
    assert!(first.next_cursor.is_some());

    let second = store
        .unacknowledged(32, first.next_cursor.as_ref())
        .await
        .unwrap();
    assert_eq!(second.items.len(), 5);
    assert_eq!(second.items[0].run_id, ids[28]);
    assert_eq!(second.items[4].run_id, ids[32]);
    assert_eq!(second.next_cursor, None);

    // Verify continuation query uses partial index + rowid range seek (no prefix rescan).
    let details: Vec<String> = sqlx::query(
        "EXPLAIN QUERY PLAN
         SELECT rowid, run_id FROM schedule_run_attempts
         WHERE pending_delivery = 1 AND rowid > 10
         ORDER BY rowid ASC LIMIT 1",
    )
    .fetch_all(store.0.connection_mut().await.unwrap())
    .await
    .unwrap()
    .into_iter()
    .map(|row| sqlx::Row::get::<String, _>(&row, "detail"))
    .collect();
    assert!(
        details
            .iter()
            .any(|detail| detail.contains("schedule_run_attempts_pending")
                && detail.contains("rowid>?")),
        "expected partial index + rowid range seek, got {details:?}"
    );
}

#[tokio::test]
async fn full_disk_does_not_consume_a_schedule_claim() {
    let root = tempfile::tempdir().unwrap();
    let mut store = ScheduleAttemptStore::open(&root.path().join(crate::MACHINE_LOCAL_DATABASE))
        .await
        .unwrap();
    let now = "2030-01-01T12:00:00Z".parse().unwrap();
    let id = run();
    store
        .0
        .force_full_on("INSERT ON schedule_run_attempts")
        .await;
    assert!(
        matches!(store.admit_and_claim(&id,StartAttempt::AT_MARK,now).await, Err(super::ScheduleAttemptStoreError::Storage(sqlx::Error::Database(error))) if error.code().as_deref() == Some("13"))
    );
    store.0.release_full_disk().await;
    assert_eq!(
        store
            .admit_and_claim(&id, StartAttempt::AT_MARK, now)
            .await
            .unwrap(),
        ScheduleAttemptClaim::Execute
    );
    assert_ne!(
        store
            .admit_and_claim(&id, StartAttempt::AT_MARK, now)
            .await
            .unwrap(),
        ScheduleAttemptClaim::Execute
    );
}
