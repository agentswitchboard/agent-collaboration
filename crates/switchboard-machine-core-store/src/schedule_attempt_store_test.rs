#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;

fn run() -> ScheduleRunId {
    "019f0000-0000-7000-8000-000000000001"
        .to_owned()
        .try_into()
        .unwrap()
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
        ScheduleRunOutcome::TurnAccepted { accepted_at: now },
        ScheduleRunOutcome::TurnFinished {},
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
            outcomes: vec![ScheduleRunOutcome::TurnFinished {}],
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
                &ScheduleRunOutcome::TurnFinished {},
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
    .execute(&mut store.0.connection)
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
                &ScheduleRunOutcome::TurnAccepted { accepted_at: at },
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
    .fetch_all(&mut store.0.connection)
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
