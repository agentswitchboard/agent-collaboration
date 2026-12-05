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
                    None,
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
                        None,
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
                    None,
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
            None,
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

#[tokio::test]
async fn late_alarm_handling_preserves_overlap_miss_at_mark_in_both_transaction_orders() {
    for settle_timeout_first in [false, true] {
        let mut connection = store().await;
        let target = session("target");
        let mut ids = SequenceIds(0);
        // 300-second timeout; accepted at due+10s so timeout_at = due+5m10s (after the due+5m mark).
        let mut create_command = create(&target, "existingSession", json!({"kind":"none"}), 1);
        create_command["runTimeoutSeconds"] = json!(300);
        let schedule =
            created(execute(&mut connection, &owner(), create_command, &mut ids, mark(0)).await);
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
        let accepted_at = due + chrono::TimeDelta::seconds(10);
        let timeout_at = accepted_at + chrono::TimeDelta::seconds(300);
        context.now = accepted_at;
        service
            .report_run_outcome(
                &target.machine_id,
                None,
                &first.run_id,
                first.attempt,
                RunOutcome::Accepted { accepted_at },
                &mut context,
            )
            .await
            .unwrap();

        let next_mark = due + chrono::TimeDelta::minutes(5);
        if settle_timeout_first {
            context.now = timeout_at;
            assert!(matches!(
                service
                    .progress_run(&first.run_id, timeout_at, &|_| true, &mut context)
                    .await
                    .unwrap(),
                ScheduleDueResult::Applied { .. }
            ));
        }
        // Central handles the next mark (due+5m00s) late at due+5m20s, after timeout_at (due+5m10s).
        context.now = next_mark + chrono::TimeDelta::seconds(20);
        let ScheduleDueResult::Applied {
            recorded_run,
            start,
        } = service
            .fire_schedule(schedule.schedule_id(), next_mark, &|_| true, &mut context)
            .await
            .unwrap()
        else {
            panic!("expected overlap miss to apply")
        };
        assert!(recorded_run);
        assert!(
            start.is_none(),
            "predecessor was still running at the 10:05:00 mark (settle_timeout_first={settle_timeout_first})"
        );
        let previous = service
            .repository
            .run(first.run_id.as_str())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(previous.state, ScheduleRunState::TimedOut { started_at, .. } if started_at == accepted_at)
        );
        let runs = service
            .repository
            .list_runs(crate::s4b_schedule_repository::RunListRead {
                schedule: Some(schedule.schedule_id()),
                after: None,
                state: None,
                limit: 10,
                visibility: crate::s4b_schedule_repository::Visibility::for_actor(&owner(), None)
                    .unwrap(),
            })
            .await
            .unwrap();
        assert_eq!(runs.len(), 2);
        assert_eq!(
            runs[0].state,
            ScheduleRunState::Missed {
                missed_at: context.now,
                reason: crate::MissedReason::PreviousRunStillRunning,
            }
        );
    }
}

#[tokio::test]
async fn intervening_overlap_miss_does_not_hide_long_predecessor_in_either_transaction_order() {
    for settle_timeout_first in [false, true] {
        let mut connection = store().await;
        let target = session("target");
        let mut ids = SequenceIds(0);
        // 600-second timeout; accepted at 10:00:10 so timeout_at = 10:10:10 (spans 10:05 and 10:10).
        let mut create_command = create(&target, "existingSession", json!({"kind":"none"}), 1);
        create_command["runTimeoutSeconds"] = json!(600);
        let schedule =
            created(execute(&mut connection, &owner(), create_command, &mut ids, mark(0)).await);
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
            panic!("expected 10:00 start")
        };
        let accepted_at = due + chrono::TimeDelta::seconds(10);
        let timeout_at = accepted_at + chrono::TimeDelta::seconds(600);
        context.now = accepted_at;
        service
            .report_run_outcome(
                &target.machine_id,
                None,
                &first.run_id,
                first.attempt,
                RunOutcome::Accepted { accepted_at },
                &mut context,
            )
            .await
            .unwrap();

        // 10:05 mark records an intervening overlap miss.
        let mark_1005 = due + chrono::TimeDelta::minutes(5);
        context.now = mark_1005;
        let ScheduleDueResult::Applied {
            recorded_run: true,
            start: None,
        } = service
            .fire_schedule(schedule.schedule_id(), mark_1005, &|_| true, &mut context)
            .await
            .unwrap()
        else {
            panic!("expected 10:05 overlap miss")
        };

        let mark_1010 = due + chrono::TimeDelta::minutes(10);
        if settle_timeout_first {
            context.now = timeout_at;
            assert!(matches!(
                service
                    .progress_run(&first.run_id, timeout_at, &|_| true, &mut context)
                    .await
                    .unwrap(),
                ScheduleDueResult::Applied { .. }
            ));
        }
        // Central handles 10:10 late at 10:10:20; 10:00 run was still active at 10:10:00.
        context.now = mark_1010 + chrono::TimeDelta::seconds(20);
        let ScheduleDueResult::Applied {
            recorded_run: true,
            start,
        } = service
            .fire_schedule(schedule.schedule_id(), mark_1010, &|_| true, &mut context)
            .await
            .unwrap()
        else {
            panic!("expected 10:10 overlap miss")
        };
        assert!(
            start.is_none(),
            "intervening 10:05 miss must not hide 10:00 predecessor (settle_timeout_first={settle_timeout_first})"
        );
        let runs = service
            .repository
            .list_runs(crate::s4b_schedule_repository::RunListRead {
                schedule: Some(schedule.schedule_id()),
                after: None,
                state: None,
                limit: 10,
                visibility: crate::s4b_schedule_repository::Visibility::for_actor(&owner(), None)
                    .unwrap(),
            })
            .await
            .unwrap();
        assert_eq!(runs.len(), 3);
        assert_eq!(
            runs[0].state,
            ScheduleRunState::Missed {
                missed_at: context.now,
                reason: crate::MissedReason::PreviousRunStillRunning,
            }
        );
    }
}
