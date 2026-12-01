//! Reducer-level counterexamples for approval guards the store never exercises.
//!
//! The store looks a request up by the key it is about to apply, so the reducer's own key,
//! route and stop-family checks are shadowed by that lookup. These tests drive
//! `ApprovalLifecycle` directly with the inputs only a broken caller could produce, so each
//! inner guard has a test that fails when that guard alone is removed
//! (guard map G10, G13, G19, G22, G23, G24, G30).
use approval_request_protocol::{
    CallOffer, DeliverEndingReply, DeliverEndingRequest, InvocationDigest, ParkedCallHolder,
    ProviderStopCause, Raise, RaiseReply, SessionCallOperation, StopReply, StopRequest,
};
use central_engine_model::{Context, Machine, TransitionError};
use fleet_approvals::{
    ApprovalEffect, ApprovalEvent, ApprovalLifecycle, ApprovalReceipt, ApprovalRefusal,
    ApprovalRequestKey, ApprovalRouting, ApprovalRun, ApprovalState, ProviderSessionAvailability,
    RaiseAdmission,
};

use super::fixtures::{HOUR, UnusedIds, key, provider, provider_stop, routing, setup, time};

type Change = Result<(ApprovalState, Vec<ApprovalEffect>), TransitionError<ApprovalRefusal>>;

pub(super) fn transition(state: &ApprovalState, event: ApprovalEvent, at: i64) -> Change {
    ApprovalLifecycle::transition(
        state,
        event,
        &mut Context {
            now: time(at),
            ids: &mut UnusedIds,
        },
    )
}

pub(super) fn raise_event(
    key: &ApprovalRequestKey,
    raise: Raise,
    routing: ApprovalRouting,
    provider_session: ProviderSessionAvailability,
) -> ApprovalEvent {
    ApprovalEvent::Raise {
        key: key.clone(),
        raise: Box::new(raise),
        routing,
        admission: RaiseAdmission {
            provider_session,
            outstanding: 0,
        },
    }
}

pub(super) fn unproven_call(key: &ApprovalRequestKey, run: &ApprovalRun) -> Raise {
    let (_, _, target, _) = setup();
    Raise::UnprovenCall {
        request_id: key.request_id.clone(),
        holder: ParkedCallHolder {
            router_run: run.router_run.clone(),
        },
        invocation: InvocationDigest::from_bound_bytes(b"guard witness call"),
        offer: CallOffer {
            operation: SessionCallOperation::EndSessionForGood {
                session_id: target.session_id,
            },
        },
    }
}

fn reply_of(effects: &[ApprovalEffect]) -> &ApprovalReceipt {
    let Some(ApprovalEffect::Reply(receipt)) = effects.last() else {
        panic!("expected a final reply, got {effects:?}");
    };
    receipt
}

#[test]
fn a_raise_for_another_request_or_run_is_refused_without_saving() {
    // Arrange
    let (_, run, requester, _) = setup();
    let applied_key = key(&run, 1);
    let other_request = provider(&key(&run, 2), &requester, "Another request");
    let other_run = ApprovalRun {
        router_run: super::fixtures::router_run(0x9100),
        ..run
    };
    let other_run_raise = provider(&key(&other_run, 1), &requester, "Another run");

    for (raise, other) in [
        (other_request, "another request"),
        (other_run_raise, "another run"),
    ] {
        // Act
        let (next, effects) = transition(
            &ApprovalState::Unraised,
            raise_event(
                &applied_key,
                raise,
                routing(None),
                ProviderSessionAvailability::Live,
            ),
            0,
        )
        .expect("a mismatched raise is a reply, not a refusal");

        // Assert
        assert_eq!(
            next,
            ApprovalState::Unraised,
            "a raise for {other} was saved under the applied key"
        );
        assert_eq!(
            reply_of(&effects),
            &ApprovalReceipt::Raise(RaiseReply::ContentsDiffer {})
        );
    }
}

/// A stop marker saved under `saved_key` that binds `digest`, as the reducer writes it.
fn marker_under(
    saved_key: &ApprovalRequestKey,
    digest: approval_request_protocol::RequestContentsDigest,
) -> ApprovalState {
    let (marker, _) = transition(
        &ApprovalState::Unraised,
        ApprovalEvent::Stop {
            key: saved_key.clone(),
            request: StopRequest::Provider {
                request_id: saved_key.request_id.clone(),
                router_run: saved_key.run.router_run.clone(),
                contents_digest: digest,
                cause: ProviderStopCause::AskReplaced,
            },
        },
        0,
    )
    .expect("an unseen stop leaves a marker");
    assert!(matches!(marker, ApprovalState::StoppedBeforeRaise { .. }));
    marker
}

#[test]
fn a_raise_against_a_row_saved_under_another_key_is_refused() {
    // Arrange: the row holds another run's stop marker binding this raise's own contents.
    let (_, run, requester, _) = setup();
    let applied_key = key(&run, 1);
    let raise = provider(&applied_key, &requester, "Saved under another key");
    let other_run = ApprovalRun {
        router_run: super::fixtures::router_run(0x9102),
        ..run
    };
    let saved = marker_under(&key(&other_run, 1), raise.contents_digest().unwrap());

    // Act
    let (next, effects) = transition(
        &saved,
        raise_event(
            &applied_key,
            raise,
            routing(None),
            ProviderSessionAvailability::Live,
        ),
        0,
    )
    .expect("a raise against another key's row is a reply, not a refusal");

    // Assert
    assert_eq!(
        reply_of(&effects),
        &ApprovalReceipt::Raise(RaiseReply::ContentsDiffer {}),
        "a raise was answered from a row saved under another key"
    );
    assert_eq!(next, saved);
}

#[test]
fn a_stop_against_a_row_saved_under_another_key_is_not_visible() {
    // Arrange: the row holds another run's stop marker binding the same contents.
    let (_, run, requester, _) = setup();
    let applied_key = key(&run, 1);
    let digest = provider(&applied_key, &requester, "Stopped under another key")
        .contents_digest()
        .unwrap();
    let other_run = ApprovalRun {
        router_run: super::fixtures::router_run(0x9103),
        ..run
    };
    let saved = marker_under(&key(&other_run, 1), digest.clone());
    let stop = StopRequest::Provider {
        request_id: applied_key.request_id.clone(),
        router_run: applied_key.run.router_run.clone(),
        contents_digest: digest,
        cause: ProviderStopCause::AskReplaced,
    };

    // Act
    let (next, effects) = transition(
        &saved,
        ApprovalEvent::Stop {
            key: applied_key,
            request: stop,
        },
        0,
    )
    .expect("a stop against another key's row is a reply, not a refusal");

    // Assert
    assert_eq!(
        reply_of(&effects),
        &ApprovalReceipt::Stop(StopReply::NotVisible {}),
        "a stop was answered from a row saved under another key"
    );
    assert_eq!(next, saved);
}

#[test]
fn a_stop_for_another_request_or_run_is_not_visible_and_leaves_no_marker() {
    // Arrange
    let (_, run, requester, _) = setup();
    let applied_key = key(&run, 1);
    let other_request = provider_stop(&provider(&key(&run, 2), &requester, "Another request"));
    let other_run = StopRequest::Provider {
        request_id: applied_key.request_id.clone(),
        router_run: super::fixtures::router_run(0x9101),
        contents_digest: provider(&applied_key, &requester, "Another run")
            .contents_digest()
            .unwrap(),
        cause: ProviderStopCause::AskReplaced,
    };

    for (request, other) in [
        (other_request, "another request"),
        (other_run, "another run"),
    ] {
        // Act
        let (next, effects) = transition(
            &ApprovalState::Unraised,
            ApprovalEvent::Stop {
                key: applied_key.clone(),
                request,
            },
            0,
        )
        .expect("a mismatched stop is a reply, not a refusal");

        // Assert
        assert_eq!(
            next,
            ApprovalState::Unraised,
            "a stop for {other} left a stop marker under the applied key"
        );
        assert_eq!(
            reply_of(&effects),
            &ApprovalReceipt::Stop(StopReply::NotVisible {})
        );
    }
}

#[test]
fn an_unproven_call_routed_to_a_parent_is_an_invalid_initial_route() {
    // Arrange
    let (_, run, _, parent) = setup();
    let approval_key = key(&run, 1);
    let raise = unproven_call(&approval_key, &run);

    // Act
    let result = transition(
        &ApprovalState::Unraised,
        raise_event(
            &approval_key,
            raise,
            routing(Some(&parent)),
            ProviderSessionAvailability::SessionFree,
        ),
        0,
    );

    // Assert
    assert!(
        matches!(
            result,
            Err(TransitionError::Domain(
                ApprovalRefusal::InvalidInitialRoute
            ))
        ),
        "an unproven call routed to a parent was admitted: {result:?}"
    );
}

#[test]
fn a_raise_whose_family_disagrees_with_its_session_availability_is_an_invalid_route() {
    // Arrange
    let (_, run, requester, _) = setup();
    let approval_key = key(&run, 1);
    let cases = [
        (
            unproven_call(&approval_key, &run),
            ProviderSessionAvailability::Live,
        ),
        (
            unproven_call(&approval_key, &run),
            ProviderSessionAvailability::NotAvailable,
        ),
        (
            provider(&approval_key, &requester, "No session"),
            ProviderSessionAvailability::SessionFree,
        ),
    ];

    for (raise, availability) in cases {
        // Act
        let result = transition(
            &ApprovalState::Unraised,
            raise_event(&approval_key, raise, routing(None), availability),
            0,
        );

        // Assert
        assert!(
            matches!(
                result,
                Err(TransitionError::Domain(
                    ApprovalRefusal::InvalidInitialRoute
                ))
            ),
            "a raise family that disagrees with session availability {availability:?} was admitted: {result:?}"
        );
    }
}

/// Raises `raise` under `approval_key` at time 0 and times it out at its deadline, returning
/// the ended state and the frame the holder is offered.
pub(super) fn timed_out(
    approval_key: &ApprovalRequestKey,
    raise: Raise,
    availability: ProviderSessionAvailability,
) -> (ApprovalState, DeliverEndingRequest) {
    let (waiting, _) = transition(
        &ApprovalState::Unraised,
        raise_event(approval_key, raise, routing(None), availability),
        0,
    )
    .expect("the raise is admitted");
    let (ended, effects) = transition(
        &waiting,
        ApprovalEvent::Alarm {
            deadline: time(HOUR),
        },
        HOUR,
    )
    .expect("the deadline alarm ends the request");
    let frame = effects
        .iter()
        .find_map(|effect| match effect {
            ApprovalEffect::OfferEnding { request, .. } => Some((**request).clone()),
            _ => None,
        })
        .expect("a timed-out ending is offered to the holder");
    (ended, frame)
}

#[test]
fn a_provider_stop_cannot_close_an_owed_unproven_call_ending_with_the_same_digest() {
    // Arrange
    let (_, run, _, _) = setup();
    let approval_key = key(&run, 1);
    let raise = unproven_call(&approval_key, &run);
    let digest = raise.contents_digest().unwrap();
    let (ended, _) = timed_out(
        &approval_key,
        raise,
        ProviderSessionAvailability::SessionFree,
    );
    let provider_family_stop = StopRequest::Provider {
        request_id: approval_key.request_id.clone(),
        router_run: run.router_run,
        contents_digest: digest,
        cause: ProviderStopCause::AskWithdrawn,
    };

    // Act
    let (next, effects) = transition(
        &ended,
        ApprovalEvent::Stop {
            key: approval_key,
            request: provider_family_stop,
        },
        HOUR + 1,
    )
    .expect("a stop from the other family is a reply");

    // Assert
    assert_eq!(
        next, ended,
        "a provider-family stop closed an owed unproven-call ending"
    );
    assert_eq!(
        reply_of(&effects),
        &ApprovalReceipt::Stop(StopReply::NotVisible {})
    );
}

#[test]
fn a_stop_with_other_contents_neither_ends_a_waiting_request_nor_closes_an_owed_ending() {
    // Arrange
    let (_, run, requester, _) = setup();
    let approval_key = key(&run, 1);
    let raise = provider(&approval_key, &requester, "Stop digest");
    let other_contents = provider_stop(&provider(&approval_key, &requester, "Other contents"));
    let (waiting, _) = transition(
        &ApprovalState::Unraised,
        raise_event(
            &approval_key,
            raise.clone(),
            routing(None),
            ProviderSessionAvailability::Live,
        ),
        0,
    )
    .expect("the raise is admitted");
    let (ended, _) = timed_out(&approval_key, raise, ProviderSessionAvailability::Live);

    for (state, at, failure) in [
        (
            waiting,
            1,
            "a stop with other contents ended a waiting request",
        ),
        (
            ended,
            HOUR + 1,
            "a stop with other contents closed an owed ending",
        ),
    ] {
        // Act
        let (next, effects) = transition(
            &state,
            ApprovalEvent::Stop {
                key: approval_key.clone(),
                request: other_contents.clone(),
            },
            at,
        )
        .expect("a stop with other contents is a reply");

        // Assert
        assert_eq!(next, state, "{failure}");
        assert_eq!(
            reply_of(&effects),
            &ApprovalReceipt::Stop(StopReply::NotVisible {})
        );
    }
}

#[test]
fn a_delivery_reply_under_another_run_key_does_not_settle_the_ending() {
    // Arrange
    let (_, run, requester, _) = setup();
    let approval_key = key(&run, 1);
    let (ended, frame) = timed_out(
        &approval_key,
        provider(&approval_key, &requester, "Delivery key"),
        ProviderSessionAvailability::Live,
    );
    let other_run_key = ApprovalRequestKey {
        run: ApprovalRun {
            router_run: super::fixtures::router_run(0x9102),
            ..run
        },
        request_id: approval_key.request_id,
    };

    // Act
    let result = transition(
        &ended,
        ApprovalEvent::DeliveryReply {
            key: other_run_key,
            request: Box::new(frame),
            reply: DeliverEndingReply::Received {},
        },
        HOUR + 1,
    );

    // Assert
    assert!(
        matches!(result, Err(TransitionError::Stale)),
        "a delivery reply under another run's key settled the ending: {result:?}"
    );
}

#[test]
fn a_reoffer_before_the_deadline_leaves_a_waiting_request_alone() {
    // Arrange
    let (_, run, requester, _) = setup();
    let approval_key = key(&run, 1);
    let (waiting, _) = transition(
        &ApprovalState::Unraised,
        raise_event(
            &approval_key,
            provider(&approval_key, &requester, "Early reoffer"),
            routing(None),
            ProviderSessionAvailability::Live,
        ),
        0,
    )
    .expect("the raise is admitted");

    // Act
    let result = transition(&waiting, ApprovalEvent::Reoffer, HOUR - 1);

    // Assert
    assert!(
        matches!(result, Err(TransitionError::Stale)),
        "a reoffer before the deadline ended a waiting request: {result:?}"
    );
}

#[test]
fn a_provider_stop_cannot_end_a_waiting_unproven_call_with_the_same_digest() {
    // Arrange
    let (_, run, _, _) = setup();
    let approval_key = key(&run, 1);
    let raise = unproven_call(&approval_key, &run);
    let digest = raise.contents_digest().unwrap();
    let (waiting, _) = transition(
        &ApprovalState::Unraised,
        raise_event(
            &approval_key,
            raise,
            routing(None),
            ProviderSessionAvailability::SessionFree,
        ),
        0,
    )
    .expect("an owner-routed unproven call is admitted");
    let provider_family_stop = StopRequest::Provider {
        request_id: approval_key.request_id.clone(),
        router_run: run.router_run,
        contents_digest: digest,
        cause: ProviderStopCause::AskWithdrawn,
    };

    // Act
    let (next, effects) = transition(
        &waiting,
        ApprovalEvent::Stop {
            key: approval_key,
            request: provider_family_stop,
        },
        1,
    )
    .expect("a stop from the other family is a reply");

    // Assert
    assert_eq!(
        next, waiting,
        "a provider-family stop ended a waiting unproven call"
    );
    assert_eq!(
        reply_of(&effects),
        &ApprovalReceipt::Stop(StopReply::NotVisible {})
    );
}
