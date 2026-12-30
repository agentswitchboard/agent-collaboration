#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! What a stop of the Mac's link unit still brings to Central.

use router_clock::RuntimeClock;
use sqlx::{Connection as _, Executor as _, SqliteConnection, sqlite::SqliteConnectOptions};
use switchboard_coordination_ports::schedule_tools::{
    ScheduleEnd, ScheduleRunOutcome, ScheduleRunStateKind, ThreadOwnership, TimingRule,
};

use super::{INITIAL_INSTRUCTION, JoinedScheduleStack, next_grid_mark, run_in_state};

/// More runs than the lane to Central takes at once, several times over.
const RUNS: usize = 40;

#[tokio::test]
async fn forty_runs_that_end_at_the_stop_on_a_locked_disk_reach_central_before_the_link_goes() {
    // Arrange: running turns, and another program that holds the Mac's database.
    let mut stack = JoinedScheduleStack::start().await;
    let due = next_grid_mark(stack.clock.utc_now());
    for _ in 0..RUNS {
        stack
            .create(stack.create_arguments(
                &stack.author,
                ThreadOwnership::ExistingSession,
                TimingRule::At { at: due },
                ScheduleEnd::None {},
                900,
                INITIAL_INSTRUCTION,
            ))
            .await;
    }
    let offers = stack.start_concurrent_runs(due, RUNS).await;
    for offer in &offers {
        stack
            .report_until_applying(
                offer,
                ScheduleRunOutcome::TurnAccepted {
                    run_session_id: None,
                    accepted_at: stack.clock.utc_now(),
                },
            )
            .await;
    }
    for offer in &offers {
        run_in_state(&stack, &offer.start.run_id, ScheduleRunStateKind::Running).await;
    }
    let mut other = SqliteConnection::connect_with(
        &SqliteConnectOptions::new().filename(stack.machine_database()),
    )
    .await
    .unwrap();
    other.execute("BEGIN IMMEDIATE").await.unwrap();

    // Act: every turn ends and the Mac stops at once.
    for offer in &offers {
        offer.report(ScheduleRunOutcome::finished()).await;
    }
    let (central, still_running) = stack.stop_mac().await;

    // Assert: the disk never took an end, Central took them all.
    assert_eq!(still_running, 0);
    other.execute("ROLLBACK").await.unwrap();
    central.close().await;
}
