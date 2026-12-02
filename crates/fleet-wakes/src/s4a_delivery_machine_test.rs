//! Every R5, R9, R10 and R15 row of the delivery machine, and its declared table.
use super::*;
use crate::s4a_test_fixtures::{
    SequenceIds, as_session, at, context, handoff, owner, receipt, session,
};
use central_engine_model::check_transitions;

type Outcome = Result<(WakeDelivery, Vec<DeliveryEffect>), TransitionError<WakeRefusal>>;

const NOW: &str = "2026-12-02T10:07:00Z";

fn delivery(state: DeliveryState) -> WakeDelivery {
    WakeDelivery {
        state,
        ..WakeDelivery::pending(
            "01890f2e-7b4c-7cc0-98c4-0000000000a1"
                .to_owned()
                .try_into()
                .unwrap(),
            as_session("creator").as_creator(),
            handoff(),
        )
    }
}

fn step(state: DeliveryState, event: DeliveryEvent, now: &str) -> Outcome {
    WakeDeliveryMachine::transition(
        &delivery(state),
        event,
        &mut context(at(now), &mut SequenceIds(0x700)),
    )
}

fn lands(state: DeliveryState, event: DeliveryEvent) -> DeliveryState {
    step(state, event, NOW).unwrap().0.state
}

fn dispatching(attempt: u32, discard_on_failure: bool) -> DeliveryState {
    DeliveryState::Dispatching {
        attempt,
        discard_on_failure,
    }
}

fn uncertain(attempt: u32, discard_on_failure: bool) -> DeliveryState {
    DeliveryState::Uncertain {
        attempt,
        discard_on_failure,
    }
}

fn outcome(attempt: u32, outcome: HandoffOutcome) -> DeliveryEvent {
    DeliveryEvent::Outcome { attempt, outcome }
}

fn accepted() -> HandoffOutcome {
    HandoffOutcome::Accepted { receipt: receipt() }
}
fn not_connected() -> HandoffOutcome {
    HandoffOutcome::KnownNotSubmitted {
        reason: TemporaryFailure::MachineNotConnected,
    }
}
fn gone() -> HandoffOutcome {
    HandoffOutcome::PermanentFailure {
        reason: PermanentFailure::SessionGone,
    }
}

fn discarded(possibly_delivered: bool) -> DeliveryState {
    DeliveryState::Discarded { possibly_delivered }
}

fn retired(attempt: u32) -> DeliveryState {
    DeliveryState::Retired {
        attempt,
        reason: TemporaryFailure::MachineNotConnected,
    }
}

fn retry_at(attempt: u32) -> DeliveryState {
    DeliveryState::Retryable {
        attempt,
        next_retry_at: at("2026-12-02T10:10:00Z"),
    }
}

#[test]
fn every_delivery_state_and_event_pair_matches_the_declared_edges() {
    let states = [
        DeliveryState::Pending { next_attempt: 1 },
        dispatching(1, false),
        dispatching(2, false),
        dispatching(1, true),
        retry_at(1),
        DeliveryState::Accepted { receipt: receipt() },
        DeliveryState::Failed {
            reason: PermanentFailure::MachineRevoked,
        },
        retired(2),
        uncertain(1, false),
        uncertain(2, false),
        uncertain(1, true),
        discarded(false),
    ];
    let mut events = vec![
        DeliveryEvent::Dispatched { attempt: 1 },
        DeliveryEvent::WakePausedOrCancelled,
        DeliveryEvent::RetryDue,
        DeliveryEvent::DiscardedBy(owner()),
        DeliveryEvent::AdminRetry(owner()),
        DeliveryEvent::AdminDiscard(owner()),
    ];
    for found in [
        accepted(),
        not_connected(),
        gone(),
        HandoffOutcome::Uncertain,
    ] {
        events.push(outcome(1, found.clone()));
        events.push(outcome(2, found.clone()));
        events.push(DeliveryEvent::Reconciled(found));
    }
    let cases = states.iter().flat_map(|state| {
        events
            .iter()
            .map(|event| (delivery(state.clone()), event.clone()))
    });
    assert_eq!(
        check_transitions::<WakeDeliveryMachine>(
            cases,
            &mut context(at("2026-12-02T10:10:00Z"), &mut SequenceIds(0x800))
        ),
        Ok(())
    );
}

#[test]
fn dispatching_hands_off_the_whole_saved_message_once_per_attempt() {
    let (next, effects) = step(
        DeliveryState::Pending { next_attempt: 1 },
        DeliveryEvent::Dispatched { attempt: 1 },
        NOW,
    )
    .unwrap();
    assert_eq!(next.state, dispatching(1, false));
    assert_eq!(
        effects,
        [DeliveryEffect::SubmitHandoff {
            attempt: 1,
            request: handoff(),
        }]
    );
    assert_eq!(
        step(
            DeliveryState::Pending { next_attempt: 2 },
            DeliveryEvent::Dispatched { attempt: 1 },
            NOW
        ),
        Err(TransitionError::Domain(WakeRefusal::StaleAttempt))
    );
}

#[test]
fn r10_an_outcome_for_any_other_attempt_is_stale_and_changes_nothing() {
    for (state, attempt) in [
        (dispatching(2, false), 1),
        (dispatching(1, false), 2),
        (retry_at(1), 1),
        (DeliveryState::Pending { next_attempt: 2 }, 1),
        (DeliveryState::Accepted { receipt: receipt() }, 1),
        (uncertain(1, false), 1),
        (discarded(false), 1),
    ] {
        for found in [
            accepted(),
            not_connected(),
            gone(),
            HandoffOutcome::Uncertain,
        ] {
            assert_eq!(
                step(state.clone(), outcome(attempt, found), NOW),
                Err(TransitionError::Domain(WakeRefusal::StaleAttempt)),
                "{state:?}"
            );
        }
    }
}

#[test]
fn d5_d6_one_retry_at_the_next_mark_then_retire_and_permanent_refusals_fail_at_once() {
    assert_eq!(
        step(
            dispatching(1, false),
            outcome(1, not_connected()),
            "2026-12-02T10:07:30Z"
        )
        .unwrap()
        .0
        .state,
        retry_at(1)
    );
    assert_eq!(
        step(
            dispatching(1, false),
            outcome(1, not_connected()),
            "2026-12-02T10:10:00Z"
        )
        .unwrap()
        .0
        .state,
        DeliveryState::Retryable {
            attempt: 1,
            next_retry_at: at("2026-12-02T10:15:00Z"),
        },
        "a mark is strictly after now"
    );
    assert_eq!(
        step(retry_at(1), DeliveryEvent::RetryDue, "2026-12-02T10:09:59Z"),
        Err(TransitionError::Stale)
    );
    assert_eq!(
        step(retry_at(1), DeliveryEvent::RetryDue, "2026-12-02T10:10:00Z")
            .unwrap()
            .0
            .state,
        DeliveryState::Pending { next_attempt: 2 }
    );
    assert_eq!(
        lands(dispatching(2, false), outcome(2, not_connected())),
        retired(2)
    );
    let refused = HandoffOutcome::KnownNotSubmitted {
        reason: TemporaryFailure::RetryableRefusal,
    };
    assert_eq!(
        lands(dispatching(2, false), outcome(2, refused)),
        DeliveryState::Retired {
            attempt: 2,
            reason: TemporaryFailure::RetryableRefusal,
        }
    );
    for reason in [
        PermanentFailure::SessionGone,
        PermanentFailure::MachineRevoked,
        PermanentFailure::GenerationMismatch,
    ] {
        assert_eq!(
            lands(
                dispatching(1, false),
                outcome(1, HandoffOutcome::PermanentFailure { reason })
            ),
            DeliveryState::Failed { reason }
        );
    }
    assert_eq!(
        WakeDeliveryMachine::next_due(&delivery(retry_at(1))),
        Some(at("2026-12-02T10:10:00Z"))
    );
    assert_eq!(WakeDeliveryMachine::next_due(&delivery(retired(2))), None);
}

#[test]
fn r9_pause_or_cancel_discards_undispatched_work_and_marks_work_in_flight() {
    for state in [DeliveryState::Pending { next_attempt: 1 }, retry_at(1)] {
        assert_eq!(
            lands(state, DeliveryEvent::WakePausedOrCancelled),
            discarded(false)
        );
    }
    assert_eq!(
        lands(dispatching(1, false), DeliveryEvent::WakePausedOrCancelled),
        dispatching(1, true)
    );
    assert_eq!(
        lands(uncertain(2, false), DeliveryEvent::WakePausedOrCancelled),
        uncertain(2, true)
    );
    for state in [
        DeliveryState::Accepted { receipt: receipt() },
        DeliveryState::Failed {
            reason: PermanentFailure::SessionGone,
        },
        discarded(false),
    ] {
        assert_eq!(
            step(state, DeliveryEvent::WakePausedOrCancelled, NOW),
            Err(TransitionError::Stale)
        );
    }
}

#[test]
fn r9_a_marked_delivery_is_discarded_on_failure_but_keeps_a_late_acceptance_and_uncertainty() {
    for (attempt, failure) in [(1, not_connected()), (2, not_connected()), (1, gone())] {
        assert_eq!(
            lands(dispatching(attempt, true), outcome(attempt, failure)),
            discarded(false)
        );
    }
    assert_eq!(
        lands(dispatching(1, true), outcome(1, accepted())),
        DeliveryState::Accepted { receipt: receipt() }
    );
    assert_eq!(
        lands(dispatching(1, true), outcome(1, HandoffOutcome::Uncertain)),
        uncertain(1, true)
    );
}

#[test]
fn r15_uncertain_waits_for_reconciliation_and_never_retries_or_is_marked_delivered() {
    assert_eq!(
        lands(dispatching(1, false), outcome(1, HandoffOutcome::Uncertain)),
        uncertain(1, false)
    );
    assert_eq!(
        WakeDeliveryMachine::next_due(&delivery(uncertain(1, false))),
        None
    );
    for (event, tag) in [
        (DeliveryEvent::RetryDue, "retry_due"),
        (DeliveryEvent::Dispatched { attempt: 2 }, "dispatched"),
    ] {
        assert_eq!(
            step(uncertain(1, false), event, NOW),
            Err(TransitionError::NotAllowed {
                state: "uncertain",
                event: tag,
            })
        );
    }
    let reconcile = |state, found| lands(state, DeliveryEvent::Reconciled(found));
    assert_eq!(
        reconcile(uncertain(1, false), accepted()),
        DeliveryState::Accepted { receipt: receipt() }
    );
    assert_eq!(
        reconcile(uncertain(1, false), gone()),
        DeliveryState::Failed {
            reason: PermanentFailure::SessionGone,
        }
    );
    assert_eq!(reconcile(uncertain(1, false), not_connected()), retry_at(1));
    assert_eq!(reconcile(uncertain(2, false), not_connected()), retired(2));
    assert_eq!(
        reconcile(uncertain(1, true), not_connected()),
        discarded(false)
    );
    assert_eq!(reconcile(uncertain(1, true), gone()), discarded(false));
    assert_eq!(
        reconcile(uncertain(1, true), HandoffOutcome::Uncertain),
        uncertain(1, true)
    );
    assert_eq!(
        step(
            dispatching(1, false),
            DeliveryEvent::Reconciled(accepted()),
            NOW
        ),
        Err(TransitionError::NotAllowed {
            state: "dispatching",
            event: "reconciled",
        })
    );
}

#[test]
fn r15_only_the_owner_or_the_creator_may_give_up_on_an_uncertain_delivery() {
    for by in [owner(), as_session("creator")] {
        assert_eq!(
            lands(uncertain(1, false), DeliveryEvent::DiscardedBy(by)),
            discarded(true)
        );
    }
    for by in [as_session("target"), as_session("other")] {
        assert_eq!(
            step(uncertain(1, false), DeliveryEvent::DiscardedBy(by), NOW),
            Err(TransitionError::Domain(WakeRefusal::NotAuthorized))
        );
    }
    assert_ne!(session("target"), session("creator"));
}

#[test]
fn a_retired_delivery_is_re_armed_or_discarded_by_the_owner_alone() {
    assert_eq!(
        lands(retired(2), DeliveryEvent::AdminRetry(owner())),
        DeliveryState::Pending { next_attempt: 3 }
    );
    assert_eq!(
        lands(retired(2), DeliveryEvent::AdminDiscard(owner())),
        discarded(false)
    );
    for by in [as_session("creator"), as_session("target")] {
        for event in [
            DeliveryEvent::AdminRetry(by.clone()),
            DeliveryEvent::AdminDiscard(by),
        ] {
            assert_eq!(
                step(retired(2), event, NOW),
                Err(TransitionError::Domain(WakeRefusal::NotAuthorized))
            );
        }
    }
    // A re-armed delivery gets one try: another temporary failure retires it again.
    assert_eq!(
        lands(dispatching(3, false), outcome(3, not_connected())),
        retired(3)
    );
}

fn drawn_outcome(index: u8) -> HandoffOutcome {
    match index {
        0 => accepted(),
        1 => not_connected(),
        2 => gone(),
        _ => HandoffOutcome::Uncertain,
    }
}

fn drawn_caller(index: u8) -> WakeCaller {
    match index {
        0 => as_session("creator"),
        1 => as_session("target"),
        _ => owner(),
    }
}

fn marked(state: &DeliveryState) -> bool {
    match state {
        DeliveryState::Dispatching {
            discard_on_failure, ..
        }
        | DeliveryState::Uncertain {
            discard_on_failure, ..
        } => *discard_on_failure,
        DeliveryState::Pending { .. }
        | DeliveryState::Retryable { .. }
        | DeliveryState::Accepted { .. }
        | DeliveryState::Failed { .. }
        | DeliveryState::Retired { .. }
        | DeliveryState::Discarded { .. } => false,
    }
}

fn retried_or_failed(state: &DeliveryState) -> bool {
    match state {
        DeliveryState::Pending { .. }
        | DeliveryState::Retryable { .. }
        | DeliveryState::Retired { .. }
        | DeliveryState::Failed { .. } => true,
        DeliveryState::Dispatching { .. }
        | DeliveryState::Accepted { .. }
        | DeliveryState::Uncertain { .. }
        | DeliveryState::Discarded { .. } => false,
    }
}

#[hegel::test]
fn delivery_sequences_retry_once_fence_stale_attempts_and_keep_uncertainty(case: hegel::TestCase) {
    use hegel::generators as gs;
    let mut current = delivery(DeliveryState::Pending { next_attempt: 1 });
    let mut ever_marked = false;
    let mut now = at(NOW);
    for step in 0..case.draw(gs::integers::<u64>().min_value(1).max_value(60)) {
        now +=
            chrono::Duration::seconds(case.draw(gs::integers::<i64>().min_value(0).max_value(600)));
        let current_attempt = match current.state {
            DeliveryState::Pending { next_attempt } => next_attempt,
            DeliveryState::Dispatching { attempt, .. }
            | DeliveryState::Retryable { attempt, .. }
            | DeliveryState::Retired { attempt, .. }
            | DeliveryState::Uncertain { attempt, .. } => attempt,
            DeliveryState::Accepted { .. }
            | DeliveryState::Failed { .. }
            | DeliveryState::Discarded { .. } => 1,
        };
        // Mostly the attempt in flight, sometimes the one before or after it.
        let attempt = match case.draw(gs::integers::<u8>().max_value(3)) {
            0 => current_attempt.saturating_sub(1).max(1),
            1 => current_attempt + 1,
            _ => current_attempt,
        };
        let event = match case.draw(gs::integers::<u8>().max_value(7)) {
            0 => DeliveryEvent::Dispatched { attempt },
            1 => outcome(
                attempt,
                drawn_outcome(case.draw(gs::integers::<u8>().max_value(3))),
            ),
            2 => DeliveryEvent::WakePausedOrCancelled,
            3 => DeliveryEvent::RetryDue,
            4 => DeliveryEvent::Reconciled(drawn_outcome(
                case.draw(gs::integers::<u8>().max_value(3)),
            )),
            5 => DeliveryEvent::DiscardedBy(drawn_caller(
                case.draw(gs::integers::<u8>().max_value(2)),
            )),
            6 => DeliveryEvent::AdminRetry(drawn_caller(
                case.draw(gs::integers::<u8>().max_value(2)),
            )),
            _ => DeliveryEvent::AdminDiscard(drawn_caller(
                case.draw(gs::integers::<u8>().max_value(2)),
            )),
        };
        let tag = event.event_tag();
        let before = current.state.clone();
        let Ok((next, effects)) = central_engine_test_support::checked_step::<WakeDeliveryMachine>(
            &current,
            event,
            now,
            step * 8,
        ) else {
            continue;
        };
        match &next.state {
            DeliveryState::Retryable {
                attempt,
                next_retry_at,
            } => {
                assert_eq!(*attempt, 1, "only the first attempt is retried");
                assert!(*next_retry_at > now);
                assert!(central_engine_model::on_five_minute_grid(*next_retry_at));
            }
            DeliveryState::Retired { attempt, .. } => {
                assert!(*attempt >= 2, "retire after the retry")
            }
            DeliveryState::Discarded {
                possibly_delivered: true,
            } => assert_eq!(before.wake_view(), DeliveryView::Uncertain),
            DeliveryState::Pending { .. }
            | DeliveryState::Dispatching { .. }
            | DeliveryState::Accepted { .. }
            | DeliveryState::Failed { .. }
            | DeliveryState::Uncertain { .. }
            | DeliveryState::Discarded {
                possibly_delivered: false,
            } => {}
        }
        if ever_marked {
            assert!(
                !retried_or_failed(&next.state),
                "a marked delivery is never retried: {before:?} -> {:?}",
                next.state
            );
            assert!(
                marked(&next.state) || next.is_terminal(),
                "the mark is never cleared"
            );
        }
        if before.wake_view() == DeliveryView::Uncertain
            && next.state.wake_view() != DeliveryView::Uncertain
        {
            assert!(
                ["reconciled", "discarded_by"].contains(&tag),
                "uncertainty never resolves itself"
            );
        }
        assert_eq!(effects.is_empty(), tag != "dispatched");
        ever_marked |= marked(&next.state);
        current = next;
    }
}

#[test]
fn the_wake_learns_one_view_per_delivery_state() {
    for (state, view) in [
        (
            DeliveryState::Pending { next_attempt: 1 },
            DeliveryView::Undispatched,
        ),
        (retry_at(1), DeliveryView::Undispatched),
        (dispatching(1, true), DeliveryView::Dispatching),
        (uncertain(1, false), DeliveryView::Uncertain),
        (
            DeliveryState::Accepted { receipt: receipt() },
            DeliveryView::Accepted,
        ),
        (retired(2), DeliveryView::NotDelivered),
        (discarded(true), DeliveryView::NotDelivered),
    ] {
        assert_eq!(state.wake_view(), view);
    }
}
