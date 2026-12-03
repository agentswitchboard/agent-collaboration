#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Recovery and late reports across real SQLite write boundaries.

use super::*;
use crate::{
    ScheduleRunMachine, ScheduleRunState,
    s4b_run_model::{STARTING_RECOVERY_TIMEOUT, retry_takeup_deadline},
};
use central_engine_model::Machine;
use sqlx::{Connection, sqlite::SqliteConnectOptions};

#[tokio::test]
async fn reopening_a_committed_unsent_start_recovers_the_same_try_and_accepts_its_reports() {
    let path = tempfile::tempdir().unwrap();
    let options = SqliteConnectOptions::new()
        .filename(path.path().join("central.sqlite"))
        .create_if_missing(true);
    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    sqlx::migrate!("../fleet-storage-schema/migrations/central")
        .run(&mut conn)
        .await
        .unwrap();
    let now = mark(0);
    let target = session("target");
    let mut ids = SequenceIds(0);
    let schedule = created(
        execute(
            &mut conn,
            &owner(),
            create(&target, "existingSession", json!({"kind":"none"}), 1),
            &mut ids,
            now,
        )
        .await,
    );
    let due = schedule.next_due_at().unwrap();
    let mut tx = conn.begin().await.unwrap();
    let ScheduleDueResult::Applied {
        start: Some(first), ..
    } = ScheduleService::new(&mut Lent(&mut tx))
        .fire_schedule(
            schedule.schedule_id(),
            due,
            &|_| true,
            &mut Context {
                now: due,
                ids: &mut ids,
            },
        )
        .await
        .unwrap()
    else {
        panic!("expected the first committed start")
    };
    tx.commit().await.unwrap();
    conn.close().await.unwrap();

    let mut conn = SqliteConnection::connect_with(&options).await.unwrap();
    let mut tx = Lent(&mut conn);
    let mut service = ScheduleService::new(&mut tx);
    let mut recovered_at = due + STARTING_RECOVERY_TIMEOUT;
    for _ in 0..2 {
        let ScheduleDueResult::Applied {
            start: Some(recovered),
            ..
        } = service
            .progress_run(
                &first.run_id,
                recovered_at,
                &|_| true,
                &mut Context {
                    now: recovered_at,
                    ids: &mut ids,
                },
            )
            .await
            .unwrap()
        else {
            panic!("a lost reply must revisit the committed start")
        };
        assert!(recovered.recovery);
        assert_eq!(
            recovered,
            crate::RunStart {
                recovery: true,
                ..first.clone()
            }
        );
        recovered_at += STARTING_RECOVERY_TIMEOUT;
    }
    let mut context = Context {
        now: recovered_at,
        ids: &mut ids,
    };
    for outcome in [
        RunOutcome::Accepted {
            accepted_at: recovered_at,
        },
        RunOutcome::Finished {},
    ] {
        assert!(matches!(
            service
                .report_run_outcome(
                    &target.machine_id,
                    &first.run_id,
                    first.attempt,
                    outcome,
                    &mut context
                )
                .await
                .unwrap(),
            RunReportResult::Recorded
        ));
    }
    context.now = due + chrono::TimeDelta::minutes(5);
    assert!(
        matches!(service.fire_schedule(schedule.schedule_id(), context.now, &|_| true, &mut context).await.unwrap(),
        ScheduleDueResult::Applied { start: Some(next), .. } if next.run_id != first.run_id)
    );
}

#[tokio::test]
async fn a_start_that_never_confirms_expires_even_without_a_connected_mac() {
    let mut conn = store().await;
    let target = session("target");
    let mut ids = SequenceIds(0);
    let schedule = created(
        execute(
            &mut conn,
            &owner(),
            create(&target, "existingSession", json!({"kind":"none"}), 1),
            &mut ids,
            mark(0),
        )
        .await,
    );
    let due = schedule.next_due_at().unwrap();
    let mut tx = Lent(&mut conn);
    let mut service = ScheduleService::new(&mut tx);
    let mut context = Context {
        now: due,
        ids: &mut ids,
    };
    let ScheduleDueResult::Applied {
        start: Some(start), ..
    } = service
        .fire_schedule(schedule.schedule_id(), due, &|_| true, &mut context)
        .await
        .unwrap()
    else {
        panic!("expected the first start")
    };

    context.now = retry_takeup_deadline(due).unwrap() + chrono::TimeDelta::milliseconds(1);
    let recovery = due + STARTING_RECOVERY_TIMEOUT;
    assert!(matches!(
        service
            .progress_run(&start.run_id, recovery, &|_| false, &mut context)
            .await
            .unwrap(),
        ScheduleDueResult::Applied { start: None, .. }
    ));
    let run = service
        .repository
        .run(start.run_id.as_str())
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        run.state,
        ScheduleRunState::StartUnconfirmed { expired_at } if expired_at == context.now
    ));
    assert_eq!(ScheduleRunMachine::next_due(&run), None);
}

#[tokio::test]
async fn finish_and_failure_at_the_timeout_settle_to_timed_out_in_either_transaction_order() {
    for alarm_first in [false, true] {
        for failed in [false, true] {
            let mut conn = store().await;
            let target = session("target");
            let mut ids = SequenceIds(0);
            let schedule = created(
                execute(
                    &mut conn,
                    &owner(),
                    create(&target, "existingSession", json!({"kind":"none"}), 1),
                    &mut ids,
                    mark(0),
                )
                .await,
            );
            let due = schedule.next_due_at().unwrap();
            let mut tx = Lent(&mut conn);
            let mut service = ScheduleService::new(&mut tx);
            let mut context = Context {
                now: due,
                ids: &mut ids,
            };
            let ScheduleDueResult::Applied {
                start: Some(start), ..
            } = service
                .fire_schedule(schedule.schedule_id(), due, &|_| true, &mut context)
                .await
                .unwrap()
            else {
                panic!("expected a start")
            };
            assert!(matches!(
                service
                    .report_run_outcome(
                        &target.machine_id,
                        &start.run_id,
                        start.attempt,
                        RunOutcome::Accepted { accepted_at: due },
                        &mut context
                    )
                    .await
                    .unwrap(),
                RunReportResult::Recorded
            ));
            let timeout = due + start.timeout.duration();
            context.now = timeout;
            if alarm_first {
                service
                    .progress_run(&start.run_id, timeout, &|_| true, &mut context)
                    .await
                    .unwrap();
            }
            let late = if failed {
                RunOutcome::Failed {
                    reason: "late failure".to_owned().try_into().unwrap(),
                }
            } else {
                RunOutcome::Finished {}
            };
            let result = service
                .report_run_outcome(
                    &target.machine_id,
                    &start.run_id,
                    start.attempt,
                    late,
                    &mut context,
                )
                .await
                .unwrap();
            assert!(matches!(
                (alarm_first, result),
                (true, RunReportResult::StaleAttempt) | (false, RunReportResult::Recorded)
            ));
            if !alarm_first {
                assert!(matches!(
                    service
                        .progress_run(&start.run_id, timeout, &|_| true, &mut context)
                        .await
                        .unwrap(),
                    ScheduleDueResult::Stale
                ));
            }
            let run = service
                .repository
                .run(start.run_id.as_str())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                run.state,
                ScheduleRunState::TimedOut {
                    started_at: due,
                    timed_out_at: timeout
                }
            );
        }
    }
}

#[tokio::test]
async fn a_schedule_due_before_the_run_batch_settles_its_expired_predecessor_first() {
    let mut connection = store().await;
    let target = session("target");
    let mut ids = SequenceIds(0);
    let schedule = created(
        execute(
            &mut connection,
            &owner(),
            create(&target, "existingSession", json!({"kind":"none"}), 1),
            &mut ids,
            mark(0),
        )
        .await,
    );
    let due = schedule.next_due_at().unwrap();
    let mut tx = Lent(&mut connection);
    let mut service = ScheduleService::new(&mut tx);
    let mut context = Context {
        now: due,
        ids: &mut ids,
    };
    let ScheduleDueResult::Applied {
        start: Some(first), ..
    } = service
        .fire_schedule(schedule.schedule_id(), due, &|_| true, &mut context)
        .await
        .unwrap()
    else {
        panic!("expected the first start")
    };
    service
        .report_run_outcome(
            &target.machine_id,
            &first.run_id,
            first.attempt,
            RunOutcome::Accepted { accepted_at: due },
            &mut context,
        )
        .await
        .unwrap();

    context.now = due + chrono::TimeDelta::minutes(5);
    let previous = service
        .repository
        .run(first.run_id.as_str())
        .await
        .unwrap()
        .unwrap();
    assert!(
        matches!(previous.state, ScheduleRunState::Running { timeout_at, .. } if timeout_at <= context.now)
    );
    // Deliberately drive the schedule owner's transaction before the due run's alarm.
    let ScheduleDueResult::Applied {
        start: Some(second),
        ..
    } = service
        .fire_schedule(schedule.schedule_id(), context.now, &|_| true, &mut context)
        .await
        .unwrap()
    else {
        panic!("an already-expired predecessor cannot suppress the next mark")
    };
    assert_ne!(second.run_id, first.run_id);
    let previous = service
        .repository
        .run(first.run_id.as_str())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        previous.state,
        ScheduleRunState::TimedOut {
            started_at: due,
            timed_out_at: context.now
        }
    );
}
