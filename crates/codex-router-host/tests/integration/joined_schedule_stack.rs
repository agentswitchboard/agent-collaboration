#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Schedule and U16 run-log journeys through the real SDK, MCP, Mac link, and Central.

use std::time::Duration;

use router_clock::RuntimeClock;
use switchboard_coordination_ports::schedule_tools::{
    ScheduleAnswer, ScheduleEnd, ScheduleErrorClass, ScheduleErrorCode, ScheduleLifecycleState,
    ScheduleRunId, ScheduleRunOutcome, ScheduleRunStateKind, ScheduleRunSummaryView,
    ScheduleRunsListArguments, ScheduleToolRefusal, ScheduleToolResult,
    ScheduleUpdateInstructionArguments, StartAttempt, ThreadOwnership, Timestamp, TimingRule,
};

#[path = "joined_schedule_stack/stack_fixture.rs"]
mod stack_fixture;
use stack_fixture::{JoinedScheduleStack, RunOffer};
#[path = "joined_schedule_stack/failure_cases.rs"]
mod failure_cases;

#[path = "joined_schedule_stack/stop_cases.rs"]
mod stop_cases;

const INITIAL_INSTRUCTION: &str = "Check the build results.";
const UPDATED_INSTRUCTION: &str = "Check the build results and summarize the changes.";
const PERIOD: Duration = Duration::from_secs(300);

#[expect(
    clippy::unwrap_used,
    reason = "The fixture only advances within its fixed clock range."
)]
async fn finish(stack: &JoinedScheduleStack, offered: &RunOffer) -> ScheduleRunSummaryView {
    let due = offered.start.due_at;
    let accepted_at = stack.clock.utc_now();
    assert!(accepted_at >= due);
    stack
        .report_until_applying(offered, ScheduleRunOutcome::TurnAccepted { accepted_at })
        .await;
    let (running, _) =
        await_run_state(stack, &offered.start.run_id, ScheduleRunStateKind::Running).await;
    assert_eq!(running.state(), ScheduleRunStateKind::Running);
    assert_eq!(running.started_at(), Some(accepted_at));
    assert_eq!(running.finished_at(), None);

    stack.clock.advance(Duration::from_secs(7)).unwrap();
    let finished_at = stack.clock.utc_now();
    stack
        .report_until_applying(offered, ScheduleRunOutcome::TurnFinished {})
        .await;
    let (finished, frozen) =
        await_run_state(stack, &offered.start.run_id, ScheduleRunStateKind::Finished).await;
    assert_eq!(frozen, offered.start.frozen_instruction.as_str());
    assert_eq!(finished.state(), ScheduleRunStateKind::Finished);
    assert_eq!(finished.due_at(), due);
    assert_eq!(finished.started_at(), Some(accepted_at));
    assert_eq!(finished.finished_at(), Some(finished_at));
    assert_eq!(finished.retry_count(), StartAttempt::AT_MARK);
    finished
}

#[expect(
    clippy::panic,
    reason = "A joined fixture must fail if Central never records the report."
)]
async fn await_run_state(
    stack: &JoinedScheduleStack,
    id: &ScheduleRunId,
    expected: ScheduleRunStateKind,
) -> (ScheduleRunSummaryView, String) {
    // The executor's callback enqueues the report locally. Keep the clock fixed
    // until the real Central read witnesses the independently delivered report.
    for _ in 0..64 {
        let seen = stack.run(id).await;
        if seen.0.state() == expected {
            return seen;
        }
    }
    panic!(
        "Central did not reach {expected:?}: {:?}",
        stack.run(id).await.0.state()
    );
}

#[expect(
    clippy::expect_used,
    reason = "The fixed fixture date has a supported next grid mark."
)]
fn next_grid_mark(now: Timestamp) -> Timestamp {
    Timestamp::from_timestamp((now.timestamp().div_euclid(300) + 1) * 300, 0)
        .expect("fixture time is within the portable UTC range")
}

#[tokio::test]
async fn coordination_creates_fires_and_reads_frozen_instructions_in_the_run_log() {
    let mut stack = JoinedScheduleStack::start().await;
    let due = next_grid_mark(stack.clock.utc_now());
    let recurring = stack.create_arguments(
        &stack.author,
        ThreadOwnership::OwnThread,
        TimingRule::Interval { seconds: 300 },
        ScheduleEnd::None {},
        900,
        INITIAL_INSTRUCTION,
    );
    stack.assert_create_only_on_coordination(&recurring).await;
    assert!(stack.list(None).await.is_empty());
    let made = stack.create(recurring.clone()).await;
    let id = made.schedule_id();
    assert_eq!(made.next_due_at(), Some(due));
    assert_eq!(made.thread_ownership(), ThreadOwnership::OwnThread);
    assert_eq!(
        stack.show(id).await,
        (made.clone(), INITIAL_INSTRUCTION.to_owned())
    );
    assert_eq!(
        stack.list(Some(stack.author.clone())).await.as_slice(),
        std::slice::from_ref(&made)
    );

    let conflicting = stack
        .client
        .schedule_create(stack.create_arguments(
            &stack.author,
            ThreadOwnership::ExistingSession,
            recurring.timing,
            ScheduleEnd::None {},
            900,
            INITIAL_INSTRUCTION,
        ))
        .await
        .unwrap();
    assert!(
        matches!(
            &conflicting,
            ScheduleToolResult::Refused(ScheduleToolRefusal::Operation(error))
                if error.code == ScheduleErrorCode::ThreadOwnedByAnotherSchedule
                    && error.class == ScheduleErrorClass::OperationConflict {}
                    && error.schedule_id.as_ref() == Some(id)
        ),
        "{conflicting:?}"
    );

    let shared = stack.create_arguments(
        &stack.shared_target,
        ThreadOwnership::ExistingSession,
        TimingRule::At {
            at: due + Duration::from_secs(3_600),
        },
        ScheduleEnd::None {},
        900,
        INITIAL_INSTRUCTION,
    );
    let first_shared = stack.create(shared.clone()).await;
    let second_shared = stack.create(shared).await;
    assert_ne!(first_shared.schedule_id(), second_shared.schedule_id());
    assert_eq!(
        stack.list(Some(stack.shared_target.clone())).await,
        [first_shared, second_shared]
    );

    let first = stack.start_run(due, id).await;
    assert_eq!(first.start.session_id, stack.author.session_id);
    assert_eq!(first.start.frozen_instruction.as_str(), INITIAL_INSTRUCTION);
    assert_eq!(first.start.attempt, StartAttempt::AT_MARK);
    let prior = finish(&stack, &first).await;
    assert_eq!(
        stack.runs(id).await.as_slice(),
        std::slice::from_ref(&prior)
    );

    let update = stack
        .client
        .schedule_update_instruction(ScheduleUpdateInstructionArguments {
            caller_session_id: stack.caller(),
            operation_id: None,
            schedule_id: id.clone(),
            instruction: UPDATED_INSTRUCTION.to_owned().try_into().unwrap(),
        })
        .await
        .unwrap();
    assert!(matches!(
        update, ScheduleToolResult::Returned(ScheduleAnswer::InstructionUpdated { schedule, .. })
            if schedule.schedule_id() == id && schedule.next_due_at() == Some(due + PERIOD)
    ));
    assert_eq!(stack.show(id).await.1, UPDATED_INSTRUCTION);
    assert_eq!(
        stack.run(prior.run_id()).await,
        (prior.clone(), INITIAL_INSTRUCTION.to_owned())
    );

    let next = stack.start_run(due + PERIOD, id).await;
    assert_eq!(next.start.session_id, stack.author.session_id);
    assert_eq!(next.start.frozen_instruction.as_str(), UPDATED_INSTRUCTION);
    assert_eq!(next.start.attempt, StartAttempt::AT_MARK);
    assert_ne!(next.start.run_id, first.start.run_id);
    let newer = finish(&stack, &next).await;
    assert_eq!(stack.runs(id).await, [newer.clone(), prior.clone()]);
    assert_run_log_continues(&stack, &newer, &prior).await;
    assert_eq!(
        stack.run(prior.run_id()).await,
        (prior, INITIAL_INSTRUCTION.to_owned())
    );
    stack.close().await;
}

#[expect(
    clippy::unwrap_used,
    reason = "The typed MCP result is the run-log page oracle."
)]
async fn assert_run_log_continues(
    stack: &JoinedScheduleStack,
    newer: &ScheduleRunSummaryView,
    older: &ScheduleRunSummaryView,
) {
    let first = ScheduleRunsListArguments {
        caller_session_id: stack.caller(),
        schedule_id: Some(newer.schedule_id().clone()),
        state: Some(ScheduleRunStateKind::Finished),
        limit: 1.try_into().unwrap(),
        after_run_id: None,
    };
    let reply = stack
        .client
        .schedule_runs_list(first.clone())
        .await
        .unwrap();
    assert!(
        matches!(reply, ScheduleToolResult::Returned(ScheduleAnswer::RunsListed {
        runs, next_after_run_id: Some(cursor), ..
    }) if runs.as_slice() == std::slice::from_ref(newer) && &cursor == newer.run_id())
    );
    let reply = stack
        .client
        .schedule_runs_list(ScheduleRunsListArguments {
            after_run_id: Some(newer.run_id().clone()),
            ..first
        })
        .await
        .unwrap();
    assert!(
        matches!(reply, ScheduleToolResult::Returned(ScheduleAnswer::RunsListed {
        runs, next_after_run_id: None, ..
    }) if runs.as_slice() == std::slice::from_ref(older))
    );
}

#[tokio::test]
async fn disable_skips_marks_and_enable_fires_the_inclusive_end_only_once() {
    let mut stack = JoinedScheduleStack::start().await;
    let first_due = next_grid_mark(stack.clock.utc_now());
    let end = first_due + PERIOD * 4;
    let made = stack
        .create(stack.create_arguments(
            &stack.author,
            ThreadOwnership::OwnThread,
            TimingRule::Interval { seconds: 300 },
            ScheduleEnd::At { at: end },
            900,
            INITIAL_INSTRUCTION,
        ))
        .await;
    let id = made.schedule_id();
    let first = stack.start_run(first_due, id).await;
    let previous = finish(&stack, &first).await;

    let disabled = stack
        .client
        .schedule_disable(stack.change(id))
        .await
        .unwrap();
    assert!(
        matches!(disabled, ScheduleToolResult::Returned(ScheduleAnswer::Disabled { schedule, .. })
        if schedule.schedule_id() == id && schedule.state() == ScheduleLifecycleState::Disabled
            && schedule.next_due_at().is_none())
    );
    for offset in 1..=3 {
        stack.quiet_to(first_due + PERIOD * offset).await;
        assert_eq!(
            stack.runs(id).await.as_slice(),
            std::slice::from_ref(&previous)
        );
    }

    let now = stack.clock.utc_now();
    let enabled = stack
        .client
        .schedule_enable(stack.change(id))
        .await
        .unwrap();
    assert!(
        matches!(enabled, ScheduleToolResult::Returned(ScheduleAnswer::Enabled { schedule, .. })
        if schedule.schedule_id() == id && schedule.state() == ScheduleLifecycleState::Active
            && schedule.next_due_at() == Some(end) && end > now)
    );
    assert_eq!(
        stack.runs(id).await.as_slice(),
        std::slice::from_ref(&previous)
    );

    let sampled_at = end + Duration::from_secs(10);
    let final_offer = stack.start_run_sampled(end, sampled_at, id).await;
    assert_eq!(final_offer.start.due_at, end);
    let (ended, _) = stack.show(id).await;
    assert_eq!(ended.state(), ScheduleLifecycleState::Finished);
    assert_eq!(*ended.ends_at(), ScheduleEnd::At { at: end });
    assert_eq!(ended.next_due_at(), None);
    let last = finish(&stack, &final_offer).await;
    assert_eq!(last.started_at(), Some(sampled_at));
    stack.quiet_to(end + PERIOD).await;
    assert_eq!(stack.runs(id).await, [last, previous]);
    stack.close().await;
}

#[tokio::test]
async fn overlapping_schedules_deliver_concurrently_through_the_real_link() {
    let mut stack = JoinedScheduleStack::start().await;
    let first_due = next_grid_mark(stack.clock.utc_now());
    let first_schedule = stack
        .create(stack.create_arguments(
            &stack.author,
            ThreadOwnership::ExistingSession,
            TimingRule::Interval { seconds: 300 },
            ScheduleEnd::None {},
            900,
            INITIAL_INSTRUCTION,
        ))
        .await;
    let second_schedule = stack
        .create(stack.create_arguments(
            &stack.author,
            ThreadOwnership::ExistingSession,
            TimingRule::Interval { seconds: 300 },
            ScheduleEnd::None {},
            900,
            INITIAL_INSTRUCTION,
        ))
        .await;

    // Drive the single shared due mark so Central dispatches both schedules to the same Mac
    // over the real WebSocket link without waiting for the first turn to finish.
    let mut offers = stack.start_concurrent_runs(first_due, 2).await;
    offers.sort_by(|a, b| {
        a.start
            .schedule_id
            .as_str()
            .cmp(b.start.schedule_id.as_str())
    });
    let mut expected_ids = vec![
        first_schedule.schedule_id().as_str().to_owned(),
        second_schedule.schedule_id().as_str().to_owned(),
    ];
    expected_ids.sort();
    let got_ids: Vec<String> = offers
        .iter()
        .map(|offer| offer.start.schedule_id.as_str().to_owned())
        .collect();
    assert_eq!(got_ids, expected_ids);

    for offer in &offers {
        let completed = finish(&stack, offer).await;
        assert_eq!(completed.state(), ScheduleRunStateKind::Finished);
    }
    stack.close().await;
}
