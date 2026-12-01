//! Reducer counterexamples for the delivery binding of an ended request (guard map G24).
//!
//! A frame equal to the stored ending already matches a consistent row, so the reducer's
//! own request-id and digest comparisons only matter when the stored ending itself disagrees
//! with the request it closes. These tests store such an ending and offer that same frame,
//! so each comparison is the only check left that can refuse it.
use approval_request_protocol::{DeliverEndingReply, DeliverEndingRequest};
use central_engine_model::TransitionError;
use fleet_approvals::{
    ApprovalEvent, ApprovalRequestKey, ApprovalState, EndedApproval, ProviderSessionAvailability,
};

use super::{
    fixtures::{HOUR, key, provider, request_id, setup},
    guard_witness_reducer::{timed_out, transition},
};

/// The same frame with one wire field replaced.
fn rebound(
    frame: &DeliverEndingRequest,
    field: &str,
    value: serde_json::Value,
) -> DeliverEndingRequest {
    let mut wire = serde_json::to_value(frame).unwrap();
    assert_ne!(wire[field], value, "the counterexample must change {field}");
    wire[field] = value;
    serde_json::from_value(wire).unwrap()
}

/// The ended state with its stored ending replaced by `ending`.
fn storing(state: &ApprovalState, ending: DeliverEndingRequest) -> ApprovalState {
    let ApprovalState::Ended { saved, closed } = state else {
        panic!("expected an ended request, got {state:?}");
    };
    ApprovalState::Ended {
        saved: saved.clone(),
        closed: EndedApproval {
            ending,
            ..closed.clone()
        },
    }
}

/// Offers `frame` as received for `approval_key` against an ending that stores the same frame.
fn receive_stored_frame(
    ended: &ApprovalState,
    approval_key: &ApprovalRequestKey,
    frame: DeliverEndingRequest,
) -> Result<(), TransitionError<fleet_approvals::ApprovalRefusal>> {
    transition(
        &storing(ended, frame.clone()),
        ApprovalEvent::DeliveryReply {
            key: approval_key.clone(),
            request: Box::new(frame),
            reply: DeliverEndingReply::Received {},
        },
        HOUR + 1,
    )
    .map(|_| ())
}

#[test]
fn a_frame_naming_another_request_does_not_settle_an_ending_that_stores_it() {
    // Arrange
    let (_, run, requester, _) = setup();
    let approval_key = key(&run, 1);
    let (ended, frame) = timed_out(
        &approval_key,
        provider(&approval_key, &requester, "Delivery request id"),
        ProviderSessionAvailability::Live,
    );
    let other_request = rebound(
        &frame,
        "requestId",
        serde_json::json!(request_id(2).as_str()),
    );

    // Act
    let result = receive_stored_frame(&ended, &approval_key, other_request);

    // Assert
    assert!(
        matches!(result, Err(TransitionError::Stale)),
        "a frame naming another request settled the ending: {result:?}"
    );
}

#[test]
fn a_frame_with_other_contents_does_not_settle_an_ending_that_stores_it() {
    // Arrange
    let (_, run, requester, _) = setup();
    let approval_key = key(&run, 1);
    let (ended, frame) = timed_out(
        &approval_key,
        provider(&approval_key, &requester, "Delivery digest"),
        ProviderSessionAvailability::Live,
    );
    let other_digest = provider(&approval_key, &requester, "Other delivery contents")
        .contents_digest()
        .unwrap();
    let other_contents = rebound(
        &frame,
        "contentsDigest",
        serde_json::to_value(other_digest).unwrap(),
    );

    // Act
    let result = receive_stored_frame(&ended, &approval_key, other_contents);

    // Assert
    assert!(
        matches!(result, Err(TransitionError::Stale)),
        "a frame with other contents settled the ending: {result:?}"
    );
}
