#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, RowExpectation, SqlValue, Statement,
    StatementBatch,
};

use super::{JoinedScheduleStack, Timestamp, drive_alarm};
use crate::joined_schedule_stack::{INITIAL_INSTRUCTION, finish, next_grid_mark};
use router_clock::RuntimeClock;
use std::time::Duration;
use switchboard_coordination_ports::schedule_tools::{ScheduleEnd, ThreadOwnership, TimingRule};

#[tokio::test]
async fn an_idle_organization_wakes_at_retention_and_releases_the_finished_own_thread() {
    let mut stack = JoinedScheduleStack::start().await;
    let due = next_grid_mark(stack.clock.utc_now());
    let schedule = stack
        .create(stack.create_arguments(
            &stack.author,
            ThreadOwnership::OwnThread,
            TimingRule::At { at: due },
            ScheduleEnd::At { at: due },
            900,
            INITIAL_INSTRUCTION,
        ))
        .await;
    let offer = stack.start_run(due, schedule.schedule_id()).await;
    let finished = finish(&stack, &offer).await;
    let retention = finished.finished_at().unwrap() + Duration::from_secs(60 * 24 * 60 * 60);
    stack.assert_alarm(Some(retention)).await;

    let central = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap();
    let runtime = central.runtime();
    let store = runtime.statement_host();
    let rows = Statement {
        sql: "SELECT (SELECT count(*) FROM automation_schedules WHERE schedule_kind='s4b'), (SELECT count(*) FROM automation_schedule_runs)",
        args: Vec::new(),
    };
    let one = SqlValue::Integer(1.try_into().unwrap());
    assert_eq!(
        store.read(rows.clone()).await.unwrap().rows,
        [[one.clone(), one]]
    );
    drive_alarm(&stack.central, &stack.clock, retention, retention).await;
    let zero = SqlValue::Integer(0.try_into().unwrap());
    assert_eq!(store.read(rows).await.unwrap().rows, [[zero.clone(), zero]]);
    stack.assert_alarm(None).await;
    stack.close().await;
}

#[tokio::test]
async fn engine_health_reports_a_failed_s4b_subject_after_a_corrupt_schedule() {
    let mut stack = JoinedScheduleStack::start().await;
    let due: Timestamp = next_grid_mark(stack.clock.utc_now());
    let schedule = stack
        .create(stack.create_arguments(
            &stack.author,
            ThreadOwnership::ExistingSession,
            TimingRule::At { at: due },
            ScheduleEnd::None {},
            900,
            INITIAL_INSTRUCTION,
        ))
        .await;
    let central = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap();
    let runtime = central.runtime();
    let write = runtime
        .statement_host()
        .run_batch(StatementBatch {
            statements: vec![GuardedStatement {
                statement: Statement {
                    sql: "UPDATE automation_schedules SET target='damaged' WHERE automation_id=?",
                    args: vec![SqlValue::Text(schedule.schedule_id().as_str().to_owned())],
                },
                expect: RowExpectation::Exactly(1),
            }],
            alarm: AlarmUpdate::Unchanged,
        })
        .await
        .unwrap();
    assert!(matches!(write, BatchOutcome::Applied { .. }));
    stack.drive_without_start(due).await;
    let health = stack.central.engine_health().await.unwrap();
    assert_eq!(health["result"], "engineHealth");
    let item = health["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["kind"] == "s4b_schedule")
        .unwrap();
    assert_eq!(item["failing"], 1);
    assert_eq!(item["lastFailure"], "corrupt_row");
    stack.close().await;
}
