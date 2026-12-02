//! Every state a reconcile can leave a delivery in is one the S4a wire lets Central report for
//! the evidence that reconcile read (R10, R15). The mappings here are the ones Central's
//! reconcile answer must use; this test holds the machine and the wire together.
use super::tests::delivery;
use super::*;
use crate::s4a_test_fixtures::{SequenceIds, at, context, receipt};
use workspace_model::s4a_wake_wire::{DeliveryEvidence, WakeDeliveryState};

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
        DeliveryView::NotDelivered => WakeDeliveryState::NotDelivered,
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
