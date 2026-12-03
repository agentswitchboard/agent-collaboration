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
        store.unacknowledged(10).await.unwrap(),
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
        store.unacknowledged(10).await.unwrap(),
        vec![PendingScheduleAttempt {
            run_id: id.clone(),
            attempt,
            acknowledged_count: 1,
            outcomes: vec![ScheduleRunOutcome::TurnFinished {}],
        }]
    );
    store.mark_acknowledged(&id, attempt, 2, now).await.unwrap();
    assert_eq!(store.unacknowledged(10).await.unwrap(), vec![]);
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
    assert_eq!(store.replay(&id, attempt).await.unwrap(), None);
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
        store.replay(&id, StartAttempt::AT_MARK).await.unwrap(),
        Some(vec![])
    );
}
