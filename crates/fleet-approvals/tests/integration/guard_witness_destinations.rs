//! Reducer counterexamples for destination visibility and pass-on (guard map G41, G48).
//!
//! The store reads a request under the key it is about to apply and resolves the next
//! parent from the session owner. These tests give the reducer a decision under another
//! run's key and pass-ons the session owner never offers, so each reducer check is the
//! only one that can refuse them.
use central_engine_model::TransitionError;
use fleet_approvals::{
    ApprovalDecideInput, ApprovalEvent, ApprovalRefusal, ApprovalRequestKey,
    ApprovalRouteDestination, ApprovalRun, ApprovalSession, ApprovalState,
    ProviderSessionAvailability,
};

use super::{
    fixtures::{answer, key, operation_id, person, provider, router_run, routing, session, setup},
    guard_witness_reducer::{raise_event, transition},
};

/// A request raised at time 0 under `approval_key`, routed to `parent` or to People.
fn raised(
    approval_key: &ApprovalRequestKey,
    requester: &ApprovalSession,
    parent: Option<&ApprovalSession>,
) -> ApprovalState {
    transition(
        &ApprovalState::Unraised,
        raise_event(
            approval_key,
            provider(approval_key, requester, "Destination witness"),
            routing(parent),
            ProviderSessionAvailability::Live,
        ),
        0,
    )
    .expect("the raise is admitted")
    .0
}

fn pass_on_event(
    approval_key: &ApprovalRequestKey,
    from: &ApprovalSession,
    to: ApprovalRouteDestination,
) -> ApprovalEvent {
    ApprovalEvent::PassOn {
        key: approval_key.clone(),
        live_parent: from.clone(),
        to,
    }
}

#[test]
fn a_decision_under_another_runs_key_leaves_the_request_waiting() {
    // Arrange
    let (_, run, requester, _) = setup();
    let applied = key(&run, 1);
    let waiting = raised(&applied, &requester, None);
    let other_run_key = ApprovalRequestKey {
        run: ApprovalRun {
            router_run: router_run(0x9103),
            ..run
        },
        request_id: applied.request_id.clone(),
    };

    // Act
    let (next, _) = transition(
        &waiting,
        ApprovalEvent::Decide {
            key: other_run_key,
            actor: person(11),
            request: ApprovalDecideInput {
                request_id: applied.request_id,
                operation_id: operation_id(1),
                value: answer(1),
            },
        },
        1,
    )
    .expect("a decision under another key is a reply");

    // Assert
    assert_eq!(
        next, waiting,
        "a decision under another run's key ended the request"
    );
}

#[test]
fn a_pass_on_cannot_return_the_request_to_an_earlier_parent() {
    // Arrange: the first parent has passed the request on to a second.
    let (_, run, requester, first_parent) = setup();
    let second_parent = session(&run.enrollment, 8004);
    let approval_key = key(&run, 1);
    let waiting = raised(&approval_key, &requester, Some(&first_parent));
    let (passed, _) = transition(
        &waiting,
        pass_on_event(
            &approval_key,
            &first_parent,
            ApprovalRouteDestination::Session(second_parent.clone()),
        ),
        1,
    )
    .expect("the first parent passes the request on");

    // Act
    let result = transition(
        &passed,
        pass_on_event(
            &approval_key,
            &second_parent,
            ApprovalRouteDestination::Session(first_parent),
        ),
        2,
    );

    // Assert
    assert!(
        matches!(
            result,
            Err(TransitionError::Domain(
                ApprovalRefusal::InvalidInitialRoute
            ))
        ),
        "a pass-on returned the request to an earlier parent: {result:?}"
    );
}

#[test]
fn a_pass_on_cannot_route_the_request_to_its_requester() {
    // Arrange
    let (_, run, requester, parent) = setup();
    let approval_key = key(&run, 1);
    let waiting = raised(&approval_key, &requester, Some(&parent));

    // Act
    let result = transition(
        &waiting,
        pass_on_event(
            &approval_key,
            &parent,
            ApprovalRouteDestination::Session(requester),
        ),
        1,
    );

    // Assert
    assert!(
        matches!(
            result,
            Err(TransitionError::Domain(
                ApprovalRefusal::InvalidInitialRoute
            ))
        ),
        "a pass-on routed the request to its requester: {result:?}"
    );
}
