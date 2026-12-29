//! Every state a reconcile can leave a delivery in is one the S4a wire lets Central report for
//! the evidence that reconcile read (R10, R15); every discard keeps whether the session may
//! already have the message; and every report a cancel makes has its own wire outcome. The
//! mappings here are the ones Central's answers must use; this test holds the machines and the
//! wire together.
use super::tests::delivery;
use super::{
    DeliveryEvent, DeliveryState, DeliveryView, HandoffOutcome, PermanentFailure, TemporaryFailure,
    WakeDeliveryMachine,
};
use crate::s4a_test_fixtures::{SequenceIds, as_session, at, context, owner, receipt, repeating};
use crate::s4a_wake_machine::{DeliveryReport, WakeEffect, WakeEvent, WakeMachine};
use central_engine_model::Machine;
use workspace_model::automation_timing::WakeState;
use workspace_model::s4a_wake_wire::{CancelDeliveryOutcome, DeliveryEvidence, WakeDeliveryState};

const NOW: &str = "2026-12-02T10:07:00Z";

/// The evidence a reconcile reports for what the lookup found.
fn evidence_of(outcome: &HandoffOutcome) -> DeliveryEvidence {
    match outcome {
        HandoffOutcome::Accepted { receipt } => DeliveryEvidence::AcceptedBySession {
            accepted_at: receipt.accepted_at,
        },
        HandoffOutcome::KnownNotSubmitted { .. } | HandoffOutcome::PermanentFailure { .. } => {
            DeliveryEvidence::NotDelivered {}
        }
        HandoffOutcome::Uncertain => DeliveryEvidence::NoEvidence {},
    }
}

/// The wire state for what the wake machine learns about a delivery.
fn wire_state(view: DeliveryView) -> WakeDeliveryState {
    match view {
        DeliveryView::Undispatched => WakeDeliveryState::Undispatched,
        DeliveryView::Dispatching => WakeDeliveryState::Dispatching,
        DeliveryView::Uncertain => WakeDeliveryState::Uncertain,
        DeliveryView::Accepted => WakeDeliveryState::Accepted,
        DeliveryView::NotDelivered { .. } => WakeDeliveryState::NotDelivered,
        DeliveryView::DiscardedPossiblyDelivered => WakeDeliveryState::DiscardedPossiblyDelivered,
    }
}

#[test]
fn every_reconciled_delivery_state_is_one_the_wire_allows_for_its_evidence() {
    // Arrange: every lookup result, for a first and a second attempt, with the wake running
    // and after a pause or cancel.
    let outcomes = [
        HandoffOutcome::Accepted { receipt: receipt() },
        HandoffOutcome::KnownNotSubmitted {
            reason: TemporaryFailure::MachineNotConnected,
        },
        HandoffOutcome::KnownNotSubmitted {
            reason: TemporaryFailure::RetryableRefusal,
        },
        HandoffOutcome::PermanentFailure {
            reason: PermanentFailure::SessionGone,
        },
        HandoffOutcome::PermanentFailure {
            reason: PermanentFailure::MachineRevoked,
        },
        HandoffOutcome::PermanentFailure {
            reason: PermanentFailure::GenerationMismatch,
        },
        HandoffOutcome::Uncertain,
    ];
    let mut reached = Vec::new();

    for attempt in [1, 2] {
        for discard_on_failure in [false, true] {
            for outcome in &outcomes {
                // Act
                let (settled, _) = WakeDeliveryMachine::transition(
                    &delivery(DeliveryState::Uncertain {
                        attempt,
                        discard_on_failure,
                    }),
                    DeliveryEvent::Reconciled {
                        attempt,
                        outcome: outcome.clone(),
                    },
                    &mut context(at(NOW), &mut SequenceIds(0x900)),
                )
                .unwrap();

                // Assert
                let evidence = evidence_of(outcome);
                let state = wire_state(settled.state.wake_view());
                assert!(
                    evidence.allows_state(state),
                    "attempt {attempt}, discard {discard_on_failure}, {outcome:?}: the wire must \
                     carry {state:?} for {evidence:?}"
                );
                if !reached.contains(&state) {
                    reached.push(state);
                }
            }
        }
    }
    // The queued retry (R10) is among the states a reconcile reaches, beside the three others.
    for state in [
        WakeDeliveryState::Undispatched,
        WakeDeliveryState::NotDelivered,
        WakeDeliveryState::Accepted,
        WakeDeliveryState::Uncertain,
    ] {
        assert!(
            reached.contains(&state),
            "{state:?} is reached: {reached:?}"
        );
    }
}

/// The wire state Central reports for a delivery: its full state, not the wake's coarse view,
/// so a discard after a lost hand-off keeps saying the session may have the message.
fn delivery_wire_state(state: &DeliveryState) -> WakeDeliveryState {
    match state {
        DeliveryState::Pending { .. } | DeliveryState::Retryable { .. } => {
            WakeDeliveryState::Undispatched
        }
        DeliveryState::Dispatching { .. } => WakeDeliveryState::Dispatching,
        DeliveryState::Uncertain { .. } => WakeDeliveryState::Uncertain,
        DeliveryState::Accepted { .. } => WakeDeliveryState::Accepted,
        DeliveryState::Failed { .. }
        | DeliveryState::Retired { .. }
        | DeliveryState::Discarded {
            possibly_delivered: false,
        } => WakeDeliveryState::NotDelivered,
        DeliveryState::Discarded {
            possibly_delivered: true,
        } => WakeDeliveryState::DiscardedPossiblyDelivered,
    }
}

#[test]
fn every_discard_keeps_whether_the_session_may_already_have_the_message() {
    // Arrange: every transition that discards a delivery.
    let retry_at = at("2026-12-02T10:10:00Z");
    let discards = [
        (
            DeliveryState::Pending { next_attempt: 1 },
            DeliveryEvent::WakePausedOrCancelled,
        ),
        (
            DeliveryState::Retryable {
                attempt: 1,
                next_retry_at: retry_at,
            },
            DeliveryEvent::WakePausedOrCancelled,
        ),
        (
            DeliveryState::Dispatching {
                attempt: 1,
                discard_on_failure: true,
            },
            DeliveryEvent::Outcome {
                attempt: 1,
                outcome: HandoffOutcome::PermanentFailure {
                    reason: PermanentFailure::SessionGone,
                },
            },
        ),
        (
            DeliveryState::Uncertain {
                attempt: 1,
                discard_on_failure: true,
            },
            DeliveryEvent::Reconciled {
                attempt: 1,
                outcome: HandoffOutcome::KnownNotSubmitted {
                    reason: TemporaryFailure::MachineNotConnected,
                },
            },
        ),
        (
            DeliveryState::Uncertain {
                attempt: 2,
                discard_on_failure: false,
            },
            DeliveryEvent::DiscardedBy(as_session("creator")),
        ),
        (
            DeliveryState::Uncertain {
                attempt: 1,
                discard_on_failure: true,
            },
            DeliveryEvent::DiscardedBy(owner()),
        ),
        (
            DeliveryState::Retired {
                attempt: 2,
                reason: TemporaryFailure::MachineNotConnected,
            },
            DeliveryEvent::AdminDiscard(owner()),
        ),
    ];

    for (from, event) in discards {
        // Act
        let (settled, _) = WakeDeliveryMachine::transition(
            &delivery(from.clone()),
            event.clone(),
            &mut context(at(NOW), &mut SequenceIds(0xa00)),
        )
        .unwrap();

        // Assert: a discard after a lost hand-off says so; any other never claims it.
        let DeliveryState::Discarded { possibly_delivered } = settled.state else {
            panic!("{from:?} with {event:?} discards: {:?}", settled.state);
        };
        let lost_handoff = matches!(from, DeliveryState::Uncertain { .. })
            && matches!(event, DeliveryEvent::DiscardedBy(_));
        assert_eq!(possibly_delivered, lost_handoff, "{from:?} with {event:?}");
        let wire = delivery_wire_state(&settled.state);
        assert_eq!(
            wire == WakeDeliveryState::DiscardedPossiblyDelivered,
            possibly_delivered,
            "{from:?} with {event:?} reports {wire:?}"
        );
        assert_eq!(
            wire_state(settled.state.wake_view()),
            wire,
            "the wake learns the same: {from:?} with {event:?}"
        );
    }
}

/// The wire outcome a cancel answer carries for what the wake machine reported.
fn cancel_outcome(report: DeliveryReport) -> CancelDeliveryOutcome {
    match report {
        DeliveryReport::NoDelivery => CancelDeliveryOutcome::NoDelivery,
        DeliveryReport::Pending => CancelDeliveryOutcome::StillPending,
        DeliveryReport::Dropped => CancelDeliveryOutcome::Dropped,
        DeliveryReport::InProgress => CancelDeliveryOutcome::HandoffInFlight,
        DeliveryReport::Uncertain => CancelDeliveryOutcome::PossiblyDelivered,
        DeliveryReport::Accepted => CancelDeliveryOutcome::AlreadyAccepted,
        DeliveryReport::NotDelivered => CancelDeliveryOutcome::NotDelivered,
        DeliveryReport::DiscardedPossiblyDelivered => {
            CancelDeliveryOutcome::DiscardedPossiblyDelivered
        }
    }
}

#[test]
fn every_report_a_cancel_makes_has_its_own_wire_outcome() {
    // Arrange
    let reports = [
        DeliveryReport::NoDelivery,
        DeliveryReport::Pending,
        DeliveryReport::Dropped,
        DeliveryReport::InProgress,
        DeliveryReport::Uncertain,
        DeliveryReport::Accepted,
        DeliveryReport::NotDelivered,
        DeliveryReport::DiscardedPossiblyDelivered,
    ];

    // Act
    let mut outcomes: Vec<CancelDeliveryOutcome> = reports
        .iter()
        .map(|report| cancel_outcome(*report))
        .collect();
    let words: Vec<String> = outcomes
        .iter()
        .map(|outcome| serde_json::to_string(outcome).unwrap())
        .collect();
    outcomes.dedup();

    // Assert: no two reports share a wire outcome, so none is flattened into another.
    assert_eq!(outcomes.len(), reports.len(), "{words:?}");
    let mut unique = words.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), reports.len(), "{words:?}");
}

#[test]
fn cancelling_a_wake_whose_uncertain_delivery_was_discarded_says_the_session_may_have_it() {
    // Arrange: a wake fired at 10:05; its delivery's hand-off result was lost, and the
    // creator then discarded it. The driver reports the discard back to the wake.
    let mut ids = SequenceIds(0xb00);
    let (fired, _) = WakeMachine::transition(
        &repeating("creator"),
        WakeEvent::DueReached {
            occurrence: at("2026-12-02T10:05:00Z"),
        },
        &mut context(at("2026-12-02T10:05:00Z"), &mut ids),
    )
    .unwrap();
    let delivery_id = fired.delivery.as_ref().unwrap().delivery_id.clone();
    let (discarded, _) = WakeDeliveryMachine::transition(
        &delivery(DeliveryState::Uncertain {
            attempt: 1,
            discard_on_failure: false,
        }),
        DeliveryEvent::DiscardedBy(as_session("creator")),
        &mut context(at(NOW), &mut ids),
    )
    .unwrap();
    let (told, _) = WakeMachine::transition(
        &fired,
        WakeEvent::DeliveryChanged {
            delivery_id,
            view: discarded.state.wake_view(),
        },
        &mut context(at(NOW), &mut ids),
    )
    .unwrap();

    // Act
    let (cancelled, effects) = WakeMachine::transition(
        &told,
        WakeEvent::Cancel { by: owner() },
        &mut context(at(NOW), &mut ids),
    )
    .unwrap();

    // Assert: the cancel keeps the warning on the wire and stops nothing already discarded.
    assert_eq!(cancelled.state, WakeState::Cancelled);
    let reports: Vec<DeliveryReport> = effects
        .iter()
        .filter_map(|effect| match effect {
            WakeEffect::Report(report) => Some(report.delivery),
            WakeEffect::CreateDelivery(_)
            | WakeEffect::StopDelivery { .. }
            | WakeEffect::NotifyWaiters(_) => None,
        })
        .collect();
    assert_eq!(reports, [DeliveryReport::DiscardedPossiblyDelivered]);
    assert_eq!(
        cancel_outcome(reports[0]),
        CancelDeliveryOutcome::DiscardedPossiblyDelivered
    );
    assert_eq!(effects.len(), 1, "{effects:?}");
}
