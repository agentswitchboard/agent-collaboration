#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "fixture helpers fail the test on invalid inputs or results"
)]
//! Schedule commands and engine transitions on the migrated Central store.

use central_engine_model::{Context, EngineTime};
use central_engine_test_support::sqlite::database;
use central_storage::StoreFailure;
use fleet_lent_transaction::CentralTransaction;
use serde_json::{Value, json};
use sqlx::{Sqlite, SqliteConnection};
use workspace_ids::{AutomationId, SessionRef};
use workspace_model::s4b_schedule_wire::{
    MAX_RUN_LIST_PAGE_BYTES, MAX_SCHEDULE_LIST_PAGE_BYTES, ScheduleAnswer, ScheduleErrorCode,
    ScheduleOperation, ScheduleResult, ScheduleRunId, ScheduleRunStateKind, ScheduleSummaryView,
};

use super::*;
use crate::s4b_test_fixtures::{SequenceIds, as_session, at, owner, session};
use crate::{RunOutcome, RunReportResult, ScheduleDueResult};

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

async fn store() -> SqliteConnection {
    database(&sqlx::migrate!(
        "../fleet-storage-schema/migrations/central"
    ))
    .await
}

fn operation_id(suffix: u16) -> String {
    format!("019f0000-0000-7000-8000-00000000{suffix:04x}")
}

fn create(target: &SessionRef, ownership: &str, ends_at: Value, id: u16) -> Value {
    json!({
        "kind": "create", "operationId": operation_id(id), "target": target,
        "threadOwnership": ownership, "timing": {"kind": "interval", "seconds": 300},
        "endsAt": ends_at, "instruction": "original instruction", "runTimeoutSeconds": 60,
    })
}

fn mark(minutes: i64) -> EngineTime {
    at("2026-12-02T10:00:00Z") + chrono::Duration::minutes(minutes)
}

async fn execute(
    connection: &mut SqliteConnection,
    actor: &ScheduleActor,
    command: Value,
    ids: &mut SequenceIds,
    now: EngineTime,
) -> ScheduleResult {
    let operation: ScheduleOperation = serde_json::from_value(command).unwrap();
    let mut tx = Lent(connection);
    let reply = ScheduleService::new(&mut tx)
        .execute(actor, &operation, &mut Context { now, ids }, |_, _| {
            Box::pin(async {
                Ok(crate::AdmittedScheduleRecipient::Admitted {
                    central_session_id: None,
                })
            })
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply.subject, operation.subject());
    reply.result
}

fn created(reply: ScheduleResult) -> ScheduleSummaryView {
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule, .. }) = reply else {
        panic!("expected created schedule: {reply:?}");
    };
    *schedule
}

fn error(reply: ScheduleResult) -> ScheduleErrorCode {
    let ScheduleResult::Failed(error) = reply else {
        panic!("expected a refusal: {reply:?}")
    };
    error.code
}

#[tokio::test]
async fn command_receipts_are_scoped_and_ownership_survives_disable() {
    let mut connection = store().await;
    let mut ids = SequenceIds(0);
    let actor = as_session("creator");
    let target = session("target");
    let command = create(&target, "ownThread", json!({"kind": "none"}), 1);
    let original = execute(&mut connection, &actor, command.clone(), &mut ids, mark(0)).await;
    let schedule = created(original.clone());
    let id = schedule.schedule_id();
    assert_eq!(
        execute(&mut connection, &actor, command.clone(), &mut ids, mark(1)).await,
        original
    );
    assert_eq!(
        error(execute(&mut connection, &owner(), command, &mut ids, mark(1)).await),
        ScheduleErrorCode::OperationIdReused
    );

    let disable = json!({"kind": "disable", "operationId": operation_id(2), "scheduleId": id});
    assert!(matches!(
        execute(
            &mut connection,
            &as_session("target"),
            disable,
            &mut ids,
            mark(1)
        )
        .await,
        ScheduleResult::Answered(ScheduleAnswer::Disabled { .. })
    ));
    let another = create(&target, "existingSession", json!({"kind": "none"}), 3);
    assert_eq!(
        error(execute(&mut connection, &actor, another, &mut ids, mark(1)).await),
        ScheduleErrorCode::ThreadOwnedByAnotherSchedule
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM engine_due_entries WHERE work_kind = 's4b_schedule'"
        )
        .fetch_one(&mut connection)
        .await
        .unwrap(),
        0
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM schedule_due_candidates")
            .fetch_one(&mut connection)
            .await
            .unwrap(),
        0
    );
}

#[tokio::test]
async fn decoded_schedules_refuse_identity_disagreement() {
    let mut connection = store().await;
    let mut ids = SequenceIds(0);
    let command = create(
        &session("target"),
        "existingSession",
        json!({"kind": "none"}),
        1,
    );
    let schedule = created(execute(&mut connection, &owner(), command, &mut ids, mark(0)).await);
    sqlx::query("UPDATE automation_schedules SET created_by_key = 'wrong' WHERE automation_id = ?")
        .bind(schedule.schedule_id().as_str())
        .execute(&mut connection)
        .await
        .unwrap();
    let operation = ScheduleOperation::Show {
        schedule_id: schedule.schedule_id().clone(),
    };
    let mut tx = Lent(&mut connection);
    assert!(matches!(
        ScheduleService::new(&mut tx)
            .execute(
                &owner(),
                &operation,
                &mut Context {
                    now: mark(0),
                    ids: &mut ids
                },
                |_, _| {
                    Box::pin(async {
                        Ok(crate::AdmittedScheduleRecipient::Admitted {
                            central_session_id: None,
                        })
                    })
                },
            )
            .await,
        Err(StoreFailure::Corrupt { .. })
    ));
}

#[tokio::test]
async fn schedules_and_runs_page_under_the_byte_budget_without_skipping() {
    let mut connection = store().await;
    let mut ids = SequenceIds(0);
    let escaped = "\u{1}".repeat(4096);
    let actor = as_session(&escaped);
    let target = session(&escaped);
    let mut all_schedules = Vec::new();
    let mut all_runs = Vec::new();
    for suffix in 1..=50 {
        let command = create(&target, "existingSession", json!({"kind": "none"}), suffix);
        let schedule = created(execute(&mut connection, &actor, command, &mut ids, mark(0)).await);
        let due = schedule.next_due_at().unwrap();
        let mut tx = Lent(&mut connection);
        let mut service = ScheduleService::new(&mut tx);
        let ScheduleDueResult::Applied {
            start: Some(start), ..
        } = service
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
            panic!("expected a start")
        };
        let run = start.run_id;
        let mut context = Context {
            now: due,
            ids: &mut ids,
        };
        for outcome in [
            RunOutcome::Accepted { accepted_at: due },
            RunOutcome::Failed {
                reason: "\\".repeat(4096).try_into().unwrap(),
            },
        ] {
            assert!(matches!(
                service
                    .report_run_outcome(
                        &target.machine_id,
                        None,
                        &run,
                        start.attempt,
                        outcome,
                        &mut context
                    )
                    .await
                    .unwrap(),
                RunReportResult::Recorded
            ));
        }
        all_schedules.push(schedule.schedule_id().clone());
        all_runs.push(ScheduleRunId::try_from(run.as_str().to_owned()).unwrap());
    }
    let mut listed_schedules = Vec::new();
    let mut after: Option<AutomationId> = None;
    let mut schedule_pages = 0;
    loop {
        let reply = execute(
            &mut connection,
            &actor,
            json!({"kind": "list", "limit": 50, "afterScheduleId": after}),
            &mut ids,
            mark(5),
        )
        .await;
        assert!(serde_json::to_vec(&reply).unwrap().len() <= MAX_SCHEDULE_LIST_PAGE_BYTES);
        let ScheduleResult::Answered(ScheduleAnswer::Listed {
            schedules,
            next_after_schedule_id,
            ..
        }) = reply
        else {
            panic!("expected a schedule page")
        };
        listed_schedules.extend(
            schedules
                .iter()
                .map(|schedule| schedule.schedule_id().clone()),
        );
        schedule_pages += 1;
        after = next_after_schedule_id;
        if after.is_none() {
            break;
        }
        assert!(schedule_pages < 50);
    }
    assert_eq!(listed_schedules, all_schedules);
    assert!(schedule_pages > 1);
    let mut listed_runs = Vec::new();
    let mut after = None;
    let mut run_pages = 0;
    loop {
        let reply = execute(
            &mut connection,
            &actor,
            json!({"kind": "runsList", "limit": 50, "afterRunId": after}),
            &mut ids,
            mark(5),
        )
        .await;
        assert!(serde_json::to_vec(&reply).unwrap().len() <= MAX_RUN_LIST_PAGE_BYTES);
        let ScheduleResult::Answered(ScheduleAnswer::RunsListed {
            runs,
            next_after_run_id,
            ..
        }) = reply
        else {
            panic!("expected a run page")
        };
        listed_runs.extend(runs.iter().map(|run| run.run_id().clone()));
        run_pages += 1;
        after = next_after_run_id;
        if after.is_none() {
            break;
        }
        assert!(run_pages < 50);
    }
    all_runs.reverse();
    assert_eq!(listed_runs, all_runs);
    assert!(run_pages > 1);
}

#[tokio::test]
async fn inclusive_end_fires_then_retention_releases_the_thread_only_after_60_days() {
    let mut connection = store().await;
    let mut ids = SequenceIds(0);
    let end = mark(5);
    let target = session("target");
    let mut command = create(&target, "ownThread", json!({"kind": "at", "at": end}), 1);
    command["timing"] = json!({"kind": "at", "at": end});
    let schedule = created(execute(&mut connection, &owner(), command, &mut ids, mark(0)).await);
    let id = schedule.schedule_id();
    assert_eq!(schedule.next_due_at(), Some(end));

    let mut tx = Lent(&mut connection);
    let mut service = ScheduleService::new(&mut tx);
    let mut context = Context {
        now: end,
        ids: &mut ids,
    };
    let ScheduleDueResult::Applied {
        start: Some(start), ..
    } = service
        .fire_schedule(id, end, &|_| true, &mut context)
        .await
        .unwrap()
    else {
        panic!("end mark must fire")
    };
    assert!(matches!(
        service
            .fire_schedule(id, end, &|_| true, &mut context)
            .await
            .unwrap(),
        ScheduleDueResult::Stale
    ));
    for outcome in [
        RunOutcome::Accepted { accepted_at: end },
        RunOutcome::Finished {},
    ] {
        assert!(matches!(
            service
                .report_run_outcome(
                    &target.machine_id,
                    None,
                    &start.run_id,
                    start.attempt,
                    outcome,
                    &mut context
                )
                .await
                .unwrap(),
            RunReportResult::Recorded
        ));
    }

    let retention = end + chrono::Duration::days(60);
    context.now = retention - chrono::Duration::milliseconds(1);
    assert!(matches!(
        service
            .progress_run(&start.run_id, retention, &|_| false, &mut context)
            .await
            .unwrap(),
        ScheduleDueResult::Stale
    ));
    assert!(service.repository.schedule(id).await.unwrap().is_some());
    assert!(
        service
            .repository
            .run(start.run_id.as_str())
            .await
            .unwrap()
            .is_some()
    );
    context.now = retention;
    assert!(matches!(
        service
            .progress_run(&start.run_id, retention, &|_| false, &mut context)
            .await
            .unwrap(),
        ScheduleDueResult::Applied { start: None, .. }
    ));
    assert!(
        service
            .repository
            .run(start.run_id.as_str())
            .await
            .unwrap()
            .is_none()
    );
    assert!(service.repository.schedule(id).await.unwrap().is_none());
    let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM engine_due_entries WHERE work_kind IN ('s4b_schedule', 's4b_schedule_run')").fetch_one(&mut connection).await.unwrap();
    assert_eq!(remaining, 0);
    let replacement = create(&target, "ownThread", json!({"kind": "none"}), 2);
    created(execute(&mut connection, &owner(), replacement, &mut ids, retention).await);
}

#[tokio::test]
async fn failed_dispatch_is_retried_without_leaving_a_starting_run() {
    let mut connection = store().await;
    let mut ids = SequenceIds(0);
    let target = session("target");
    let command = create(&target, "existingSession", json!({"kind": "none"}), 1);
    let schedule = created(execute(&mut connection, &owner(), command, &mut ids, mark(0)).await);
    let due = schedule.next_due_at().unwrap();
    let mut tx = Lent(&mut connection);
    let mut service = ScheduleService::new(&mut tx);
    let mut context = Context {
        now: due,
        ids: &mut ids,
    };
    let ScheduleDueResult::Applied {
        start: Some(start),
        dispatched_attachment,
        ..
    } = service
        .fire_schedule(schedule.schedule_id(), due, &|_| true, &mut context)
        .await
        .unwrap()
    else {
        panic!("expected a start")
    };
    service
        .record_start_dispatch_failed(
            &start.run_id,
            start.attempt,
            crate::StartDispatchFailure::UnsentFirstOffer {
                reason: crate::StartFailureReason::MacOffline,
                dispatched_attachment: dispatched_attachment.map(|attachment| *attachment),
            },
            &mut context,
        )
        .await
        .unwrap();
    let report = json!({"kind": "runShow", "runId": start.run_id.as_str()});
    assert!(matches!(
        execute(&mut connection, &owner(), report, &mut ids, due).await,
        ScheduleResult::Answered(ScheduleAnswer::RunShown { run, .. }) if run.state() == ScheduleRunStateKind::Retrying
    ));
    assert_eq!(
        sqlx::query_scalar::<_, i64>(
            "SELECT occurrence_ms FROM engine_due_entries WHERE work_kind = 's4b_schedule_run'"
        )
        .fetch_one(&mut connection)
        .await
        .unwrap(),
        (due + chrono::Duration::minutes(5)).timestamp_millis()
    );
}

#[tokio::test]
async fn a_submillisecond_acceptance_arms_an_executable_timeout() {
    let mut connection = store().await;
    let mut ids = SequenceIds(0);
    let target = session("target");
    let command = create(&target, "existingSession", json!({"kind": "none"}), 1);
    let schedule = created(execute(&mut connection, &owner(), command, &mut ids, mark(0)).await);
    let due = schedule.next_due_at().unwrap();
    let mut tx = Lent(&mut connection);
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
    context.now = due + chrono::TimeDelta::milliseconds(1);
    let accepted_at = due + chrono::TimeDelta::microseconds(400);
    assert!(matches!(
        service
            .report_run_outcome(
                &target.machine_id,
                None,
                &start.run_id,
                start.attempt,
                RunOutcome::Accepted { accepted_at },
                &mut context
            )
            .await
            .unwrap(),
        RunReportResult::Recorded
    ));
    let alarm = due + chrono::TimeDelta::milliseconds(60_001);
    context.now = alarm;
    assert!(matches!(
        service
            .progress_run(&start.run_id, alarm, &|_| true, &mut context)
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
    assert!(
        matches!(run.state, crate::ScheduleRunState::TimedOut { started_at, .. } if started_at == accepted_at)
    );
}

#[tokio::test]
async fn missing_live_attachment_identifies_the_session_and_keeps_dispatch_offline() {
    const CENTRAL: &str = "019f0000-0000-7000-8000-00000000a101";
    let mut connection = store().await;
    let mut tx = Lent(&mut connection);
    let mut service = ScheduleService::new(&mut tx);
    let mut ids = SequenceIds(0);
    let mut context = Context {
        now: mark(0),
        ids: &mut ids,
    };
    let command = create(
        &session("target"),
        "existingSession",
        json!({"kind":"none"}),
        1,
    );
    let operation = serde_json::from_value(command).unwrap();
    let reply = service
        .execute(&owner(), &operation, &mut context, |_, _| {
            Box::pin(async {
                Ok(AdmittedScheduleRecipient::Admitted {
                    central_session_id: Some(CENTRAL.parse().unwrap()),
                })
            })
        })
        .await
        .unwrap()
        .unwrap();
    let schedule = created(reply.result);
    context.now = schedule.next_due_at().unwrap();

    let due = service
        .fire_schedule(schedule.schedule_id(), context.now, &|_| true, &mut context)
        .await
        .unwrap();

    let ScheduleDueResult::Applied {
        recorded_run: true,
        start: None,
        dispatched_attachment: None,
        missing_live_attachment,
    } = due
    else {
        panic!("a missing attachment must keep the run offline");
    };
    assert_eq!(missing_live_attachment, Some(CENTRAL.parse().unwrap()));
}

#[path = "s4b_schedule_recovery_test.rs"]
mod recovery;

#[path = "s4b_schedule_catch_up_test.rs"]
mod catch_up;

#[path = "schedules/s4b_parity_test.rs"]
mod parity;

#[path = "schedules/s4b_schedule_cost_test.rs"]
mod schedule_cost;

#[path = "schedules/s4b_fresh_launch_test.rs"]
mod fresh_launch;
