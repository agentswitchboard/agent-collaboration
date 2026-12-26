#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! What a stop of the Mac's link unit still brings to Central.

use router_clock::RuntimeClock;
use sqlx::{Connection as _, Executor as _, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_coordination_ports::schedule_tools::{
    ScheduleEnd, ScheduleRunOutcome, ScheduleRunStateKind, ThreadOwnership, TimingRule,
};

use super::{INITIAL_INSTRUCTION, JoinedScheduleStack, await_run_state, next_grid_mark};

#[tokio::test]
async fn a_run_that_ends_at_the_stop_on_a_locked_disk_reaches_central_before_the_link_goes() {
    // Arrange: a running turn, and another program that holds the Mac's database.
    let mut stack = JoinedScheduleStack::start().await;
    let due = next_grid_mark(stack.clock.utc_now());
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
    let offer = stack.start_run(due, schedule.schedule_id()).await;
    offer
        .report(ScheduleRunOutcome::TurnAccepted {
            accepted_at: stack.clock.utc_now(),
        })
        .await;
    await_run_state(&stack, &offer.start.run_id, ScheduleRunStateKind::Running).await;
    let mut other = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(stack.machine_database()),
    )
    .await
    .unwrap();
    other.execute("BEGIN IMMEDIATE").await.unwrap();

    // Act: the turn ends and the Mac stops at once.
    offer.report(ScheduleRunOutcome::TurnFinished {}).await;
    let (central, state) = stack.stop_mac(&offer.start.run_id).await;

    // Assert: the disk never took the end, Central did.
    assert_eq!(state, "finished");
    other.execute("ROLLBACK").await.unwrap();
    central.close().await;
}
