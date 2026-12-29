//! Every R5, R9, R10 and R15 row of the delivery machine, and its declared table.
use super::{
    DeliveryEffect, DeliveryEvent, DeliveryState, DeliveryView, HandoffOutcome, PermanentFailure,
    RearmApproval, TemporaryFailure, TransitionError, WakeCaller, WakeDelivery,
    WakeDeliveryMachine, WakeRefusal,
};
use crate::s4a_test_fixtures::{
    SequenceIds, as_session, at, context, handoff, owner, receipt, session,
};
use central_engine_model::Machine;
use central_engine_model::check_transitions;

type Outcome = Result<(WakeDelivery, Vec<DeliveryEffect>), TransitionError<WakeRefusal>>;

const NOW: &str = "2026-12-02T10:07:00Z";
const DELIVERY: &str = "01890f2e-7b4c-7cc0-98c4-0000000000a1";

pub(super) fn delivery(state: DeliveryState) -> WakeDelivery {
    WakeDelivery {
        state,
        ..WakeDelivery::pending(
            DELIVERY
                .to_owned()
                .try_into()
                .unwrap_or_else(|error| panic!("fixture: {error:?}")),
            as_session("creator").as_creator(),
            handoff(),
        )
    }
}

/// An approval for the fixture delivery, as the coordinated re-arm decision issues one.
pub(super) fn approve(by: WakeCaller) -> RearmApproval {
    RearmApproval {
        delivery_id: DELIVERY
            .to_owned()
            .try_into()
            .unwrap_or_else(|error| panic!("fixture: {error:?}")),
        by,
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
    step(state, event, NOW)
        .unwrap_or_else(|error| panic!("fixture: {error:?}"))
        .0
        .state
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

fn reconciled(attempt: u32, outcome: HandoffOutcome) -> DeliveryEvent {
    DeliveryEvent::Reconciled { attempt, outcome }
}

pub(super) fn accepted() -> HandoffOutcome {
    HandoffOutcome::Accepted { receipt: receipt() }
}
pub(super) fn not_connected() -> HandoffOutcome {
    HandoffOutcome::KnownNotSubmitted {
        reason: TemporaryFailure::MachineNotConnected,
    }
}
pub(super) fn gone() -> HandoffOutcome {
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

fn every_outcome() -> [HandoffOutcome; 4] {
    [
        accepted(),
        not_connected(),
        gone(),
        HandoffOutcome::Uncertain,
    ]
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
        DeliveryEvent::AdminRetry(approve(owner())),
        DeliveryEvent::AdminDiscard(owner()),
    ];
    for found in every_outcome() {
        for attempt in [1, 2] {
            events.push(outcome(attempt, found.clone()));
            events.push(reconciled(attempt, found.clone()));
        }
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
        for found in every_outcome() {
            assert_eq!(
                step(state.clone(), outcome(attempt, found), NOW),
                Err(TransitionError::Domain(WakeRefusal::StaleAttempt)),
                "{state:?}"
            );
        }
    }
}

#[test]
fn r15_reconciliation_for_an_older_attempt_is_stale_and_leaves_the_uncertain_attempt_alone() {
    // Attempt 1's late negative evidence must not retire or discard uncertain attempt 2.
    for discard_on_failure in [false, true] {
        for found in every_outcome() {
            assert_eq!(
                step(
                    uncertain(2, discard_on_failure),
                    reconciled(1, found.clone()),
                    NOW
                ),
                Err(TransitionError::Domain(WakeRefusal::StaleAttempt)),
                "{found:?}"
            );
            assert_eq!(
                step(uncertain(1, discard_on_failure), reconciled(2, found), NOW),
                Err(TransitionError::Domain(WakeRefusal::StaleAttempt))
            );
        }
    }
    for state in [
        dispatching(1, false),
        retry_at(1),
        retired(2),
        DeliveryState::Accepted { receipt: receipt() },
    ] {
        assert_eq!(
            step(state, reconciled(1, accepted()), NOW),
            Err(TransitionError::Domain(WakeRefusal::StaleAttempt)),
            "only an uncertain attempt is reconciled"
        );
    }
}

#[test]
fn d5_d6_one_retry_at_the_next_mark_then_retire_and_permanent_refusals_fail_at_once() {
    let retried = |now| {
        step(dispatching(1, false), outcome(1, not_connected()), now)
            .unwrap()
            .0
            .state
    };
    assert_eq!(retried("2026-12-02T10:07:30Z"), retry_at(1));
    assert_eq!(
        retried("2026-12-02T10:10:00Z"),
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
    let reconcile =
        |attempt, discard, found| lands(uncertain(attempt, discard), reconciled(attempt, found));
    assert_eq!(
        reconcile(1, false, accepted()),
        DeliveryState::Accepted { receipt: receipt() }
    );
    assert_eq!(
        reconcile(1, false, gone()),
        DeliveryState::Failed {
            reason: PermanentFailure::SessionGone,
        }
    );
    assert_eq!(reconcile(1, false, not_connected()), retry_at(1));
    assert_eq!(reconcile(2, false, not_connected()), retired(2));
    assert_eq!(reconcile(1, true, not_connected()), discarded(false));
    assert_eq!(reconcile(1, true, gone()), discarded(false));
    assert_eq!(
        reconcile(1, true, HandoffOutcome::Uncertain),
        uncertain(1, true)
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
fn only_owner_or_creator_can_retry_or_discard_a_retired_delivery() {
    for by in [owner(), as_session("creator")] {
        assert_eq!(
            lands(retired(2), DeliveryEvent::AdminRetry(approve(by.clone()))),
            DeliveryState::Pending { next_attempt: 3 }
        );
        assert_eq!(
            lands(retired(2), DeliveryEvent::AdminDiscard(by)),
            discarded(false)
        );
    }
    let mut other_machine = session("creator");
    other_machine.machine_id = "01890f2e-7b4c-7cc0-98c4-0000000000bb".parse().unwrap();
    for by in [
        as_session("other"),
        as_session("target"),
        WakeCaller::Session {
            session: other_machine,
        },
    ] {
        for event in [
            DeliveryEvent::AdminRetry(approve(by.clone())),
            DeliveryEvent::AdminDiscard(by),
        ] {
            assert_eq!(
                step(retired(2), event, NOW),
                Err(TransitionError::Domain(WakeRefusal::NotAuthorized))
            );
        }
    }
    let other = RearmApproval {
        delivery_id: "01890f2e-7b4c-7cc0-98c4-0000000000a2"
            .to_owned()
            .try_into()
            .unwrap(),
        by: owner(),
    };
    assert_eq!(
        step(retired(2), DeliveryEvent::AdminRetry(other), NOW),
        Err(TransitionError::Domain(WakeRefusal::DeliverySuperseded)),
        "an approval for another delivery re-arms nothing"
    );
    // A re-armed delivery gets one try: another temporary failure retires it again.
    assert_eq!(
        lands(dispatching(3, false), outcome(3, not_connected())),
        retired(3)
    );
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
        (
            DeliveryState::Failed {
                reason: PermanentFailure::SessionClosed,
            },
            DeliveryView::NotDelivered {
                reason: Some(
                    workspace_model::s4a_wake_wire::WakeDeliveryFailureReason::SessionClosed,
                ),
            },
        ),
        (
            retired(2),
            DeliveryView::NotDelivered {
                reason: Some(
                    workspace_model::s4a_wake_wire::WakeDeliveryFailureReason::MachineNotConnected,
                ),
            },
        ),
        (
            discarded(false),
            DeliveryView::NotDelivered {
                reason: Some(workspace_model::s4a_wake_wire::WakeDeliveryFailureReason::Discarded),
            },
        ),
        (discarded(true), DeliveryView::DiscardedPossiblyDelivered),
    ] {
        assert_eq!(state.wake_view(), view);
    }
}

#[test]
fn delivery_refusals_reach_the_wire_and_old_links_still_decode() {
    use crate::s4a_delivery_store_rows::DeliveryRecord;
    use workspace_model::s4a_wake_wire::WakeDeliveryFailureReason as Reason;
    let now = at(NOW);
    for (state, reason) in [
        (retired(2), Reason::MachineNotConnected),
        (
            DeliveryState::Failed {
                reason: PermanentFailure::SessionClosed,
            },
            Reason::SessionClosed,
        ),
    ] {
        let view = crate::s4a_wake_views::delivery(&DeliveryRecord {
            delivery: delivery(state),
            covered_through_at: now,
            created_at: now,
            updated_at: now,
        });
        assert_eq!(view.failure_reason, Some(reason));
        let legacy = serde_json::json!({"deliveryId":view.delivery_id,"occurrenceId":view.occurrence_id,"coveredThroughAt":NOW,"view":"notDelivered"});
        let link: crate::s4a_wake_model::WakeDeliveryLink = serde_json::from_value(legacy).unwrap();
        assert_eq!(link.view, DeliveryView::NotDelivered { reason: None });
    }
}
