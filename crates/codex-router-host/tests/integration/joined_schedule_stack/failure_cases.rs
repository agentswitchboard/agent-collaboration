#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Run reports, timeout, overlap and exhausted retries through the joined stack.

use std::time::Duration;

use router_clock::RuntimeClock;
use switchboard_coordination_ports::schedule_tools::{
    MissedReason, RunFailureSummary, ScheduleEnd, ScheduleRunOutcome, ScheduleRunStateKind,
    StartAttempt, StartFailureReason, ThreadOwnership, TimingRule,
};

use super::{INITIAL_INSTRUCTION, JoinedScheduleStack, PERIOD, next_grid_mark, run_in_state};

#[tokio::test]
async fn failed_report_keeps_the_exact_public_summary_and_frozen_instruction() {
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
    let accepted_at = stack.clock.utc_now();
    stack
        .report_until_applying(
            &offer,
            ScheduleRunOutcome::TurnAccepted {
                run_session_id: None,
                accepted_at,
            },
        )
        .await;
    let (running, _) =
        run_in_state(&stack, &offer.start.run_id, ScheduleRunStateKind::Running).await;
    assert_eq!(running.state(), ScheduleRunStateKind::Running);
    assert_eq!(running.started_at(), Some(accepted_at));

    let summary =
        RunFailureSummary::try_from("The job ended without a result.".to_owned()).unwrap();
    stack.clock.advance(Duration::from_secs(3)).unwrap();
    let finished_at = stack.clock.utc_now();
    stack
        .report_until_applying(
            &offer,
            ScheduleRunOutcome::TurnFailed {
                run_session_id: None,
                summary: summary.clone(),
            },
        )
        .await;
    let (failed, frozen) =
        run_in_state(&stack, &offer.start.run_id, ScheduleRunStateKind::Failed).await;
    assert_eq!(failed.state(), ScheduleRunStateKind::Failed);
    assert_eq!(failed.failure_summary(), Some(&summary));
    assert_eq!(failed.due_at(), due);
    assert_eq!(failed.started_at(), Some(accepted_at));
    assert_eq!(failed.finished_at(), Some(finished_at));
    assert_eq!(frozen, INITIAL_INSTRUCTION);
    assert_eq!(stack.runs(schedule.schedule_id()).await, [failed]);
    stack.close().await;
}

#[tokio::test]
async fn overlapping_firing_is_missed_and_timeout_releases_the_mac_observer() {
    let mut stack = JoinedScheduleStack::start().await;
    let due = next_grid_mark(stack.clock.utc_now());
    let schedule = stack
        .create(stack.create_arguments(
            &stack.author,
            ThreadOwnership::ExistingSession,
            TimingRule::Interval { seconds: 300 },
            ScheduleEnd::None {},
            360,
            INITIAL_INSTRUCTION,
        ))
        .await;
    let id = schedule.schedule_id();
    let offer = stack.start_run(due, id).await;
    let accepted_at = stack.clock.utc_now();
    stack
        .report_until_applying(
            &offer,
            ScheduleRunOutcome::TurnAccepted {
                run_session_id: None,
                accepted_at,
            },
        )
        .await;

    run_in_state(&stack, &offer.start.run_id, ScheduleRunStateKind::Running).await;
    let overlap_due = due + PERIOD;
    stack.drive_without_start(overlap_due).await;
    let rows = stack.runs(id).await;
    let [missed, previous] = rows.as_slice() else {
        panic!("expected the missed and still-running occurrences: {rows:?}");
    };
    assert_eq!(previous.run_id(), &offer.start.run_id);
    assert_eq!(previous.state(), ScheduleRunStateKind::Running);
    assert_eq!(missed.state(), ScheduleRunStateKind::Missed);
    assert_eq!(
        missed.missed_reason(),
        Some(MissedReason::PreviousRunStillRunning)
    );
    assert_eq!(missed.due_at(), overlap_due);
    assert_eq!(missed.finished_at(), Some(overlap_due));
    assert_eq!(
        stack.show(id).await.0.next_due_at(),
        Some(overlap_due + PERIOD)
    );

    let timeout = accepted_at + Duration::from_secs(360);
    stack.drive_without_start(timeout).await;
    stack.clock.advance(Duration::from_secs(1)).unwrap();
    let (timed_out, frozen) = stack.run(&offer.start.run_id).await;
    assert_eq!(timed_out.state(), ScheduleRunStateKind::TimedOut);
    assert_eq!(timed_out.started_at(), Some(accepted_at));
    assert_eq!(timed_out.finished_at(), Some(timeout));
    assert_eq!(frozen, INITIAL_INSTRUCTION);
    offer.wait_for_observation_end().await;
    assert_eq!(stack.run(&offer.start.run_id).await.0, timed_out);
    stack.close().await;
}

#[tokio::test]
async fn session_busy_reuses_one_run_at_all_three_retry_marks_then_records_a_miss() {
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
    let id = schedule.schedule_id();
    let mut offer = stack.start_run(due, id).await;
    let run_id = offer.start.run_id.clone();
    for next in 1..=StartAttempt::LAST.get() {
        assert_eq!(offer.start.run_id, run_id);
        assert_eq!(offer.start.due_at, due);
        assert_eq!(offer.start.attempt.get(), next - 1);
        stack
            .report_until_applying(
                &offer,
                ScheduleRunOutcome::StartFailed {
                    reason: StartFailureReason::SessionBusy,
                },
            )
            .await;
        let retry_at = due + PERIOD * u32::from(next);
        let (retrying, instruction) =
            run_in_state(&stack, &run_id, ScheduleRunStateKind::Retrying).await;
        assert_eq!(instruction, INITIAL_INSTRUCTION);
        assert_eq!(retrying.state(), ScheduleRunStateKind::Retrying);
        assert_eq!(retrying.retry_count().get(), next);
        assert_eq!(retrying.started_at(), None);
        stack.assert_alarm(Some(retry_at)).await;
        offer = stack.start_run(retry_at, id).await;
        assert_eq!(offer.start.frozen_instruction.as_str(), INITIAL_INSTRUCTION);
    }
    assert_eq!(offer.start.attempt, StartAttempt::LAST);
    assert_eq!(offer.start.run_id, run_id);
    assert_eq!(offer.start.due_at, due);
    stack
        .report_until_applying(
            &offer,
            ScheduleRunOutcome::StartFailed {
                reason: StartFailureReason::SessionBusy,
            },
        )
        .await;
    let (missed, _) = run_in_state(&stack, &run_id, ScheduleRunStateKind::Missed).await;
    assert_eq!(missed.state(), ScheduleRunStateKind::Missed);
    assert_eq!(missed.missed_reason(), Some(MissedReason::SessionBusy));
    assert_eq!(missed.retry_count(), StartAttempt::LAST);
    assert_eq!(missed.started_at(), None);
    assert_eq!(missed.finished_at(), Some(due + PERIOD * 3));
    assert_eq!(stack.runs(id).await, [missed]);
    stack.quiet_to(due + PERIOD * 4).await;
    stack.close().await;
}
