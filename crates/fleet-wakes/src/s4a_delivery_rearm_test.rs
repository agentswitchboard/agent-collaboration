//! A retired delivery can be re-armed only while its wake may still deliver it and has no
//! other open delivery, so a wake never holds two open deliveries (R6).
use super::{
    FinishReason, TrackedWake, TransitionError, WakeCaller, WakeDelivery, WakeRefusal, WakeState,
    rearm_retired_delivery,
};
use crate::s4a_delivery_machine::DeliveryState;
use crate::s4a_handoff::TemporaryFailure;
use crate::s4a_test_fixtures::{
    SequenceIds, admitted, as_session, at, context, every, owner, repeating, until,
};
use crate::s4a_wake_machine::{WakeEffect, WakeEvent, WakeMachine};
use crate::s4a_wake_model::DeliveryView;
use central_engine_model::Machine;
use workspace_model::automation_timing::{ExpiryRule, TimingRule};

type Rearmed = Result<(TrackedWake, WakeDelivery), TransitionError<WakeRefusal>>;

/// Fires `wake` at `minute` and answers the wake and the delivery it created.
fn fire(wake: &TrackedWake, minute: &str, step: u64) -> (TrackedWake, WakeDelivery) {
    let occurrence = at(&format!("2026-12-02T{minute}:00Z"));
    let (fired, effects) = WakeMachine::transition(
        wake,
        WakeEvent::DueReached { occurrence },
        &mut context(occurrence, &mut SequenceIds(step)),
    )
    .unwrap_or_else(|error| panic!("fixture: {error:?}"));
    let new = effects
        .into_iter()
        .find_map(|effect| match effect {
            WakeEffect::CreateDelivery(new) => Some(new),
            WakeEffect::StopDelivery { .. }
            | WakeEffect::NotifyWaiters(_)
            | WakeEffect::Report(_) => None,
        })
        .unwrap_or_else(|| panic!("the wake created a delivery missing"));
    let delivery = WakeDelivery::pending(
        new.delivery_id,
        wake.definition.creator.clone(),
        new.handoff,
    );
    (fired, delivery)
}

/// The delivery retired after its retry, and the wake told so.
fn retire(wake: &mut TrackedWake, delivery: &mut WakeDelivery) {
    delivery.state = DeliveryState::Retired {
        attempt: 2,
        reason: TemporaryFailure::MachineNotConnected,
    };
    if let Some(link) = wake.delivery.as_mut() {
        link.view = delivery.state.wake_view();
    }
}

/// A repeating wake whose 10:05 delivery retired.
fn retired_repeating() -> (TrackedWake, WakeDelivery) {
    let (mut wake, mut delivery) = fire(&repeating("creator"), "10:05", 0x400);
    retire(&mut wake, &mut delivery);
    (wake, delivery)
}

fn rearm(wake: &TrackedWake, delivery: &WakeDelivery, by: &WakeCaller, now: &str) -> Rearmed {
    rearm_retired_delivery(
        wake,
        delivery,
        by,
        &mut context(at(now), &mut SequenceIds(0x500)),
    )
}

fn refused(refusal: WakeRefusal) -> Rearmed {
    Err(TransitionError::Domain(refusal))
}

#[test]
fn the_owner_re_arms_the_wake_s_latest_retired_delivery_and_the_wake_sees_it_waiting() {
    let (wake, delivery) = retired_repeating();

    let (wake_after, rearmed) = rearm(&wake, &delivery, &owner(), "2026-12-02T10:08:00Z").unwrap();

    assert_eq!(rearmed.state, DeliveryState::Pending { next_attempt: 3 });
    assert_eq!(rearmed.handoff, delivery.handoff, "the same saved message");
    let link = wake_after.delivery.as_ref().unwrap();
    assert_eq!(link.delivery_id, delivery.delivery_id);
    assert_eq!(link.view, DeliveryView::Undispatched);
    assert_eq!(wake_after.state, wake.state);
    assert_eq!(wake_after.next_due_at, wake.next_due_at);
}

#[test]
fn only_owner_or_creator_may_re_arm() {
    let (wake, delivery) = retired_repeating();
    let (_, next) = rearm(
        &wake,
        &delivery,
        &as_session("creator"),
        "2026-12-02T10:08:00Z",
    )
    .unwrap();
    assert_eq!(next.state, DeliveryState::Pending { next_attempt: 3 });
    for by in [as_session("other"), as_session("target")] {
        assert_eq!(
            rearm(&wake, &delivery, &by, "2026-12-02T10:08:00Z"),
            refused(WakeRefusal::NotAuthorized)
        );
    }
    let mut mismatched = delivery;
    mismatched.creator = as_session("other").as_creator();
    for by in [as_session("creator"), as_session("other")] {
        assert_eq!(
            rearm(&wake, &mismatched, &by, "2026-12-02T10:08:00Z"),
            refused(WakeRefusal::NotAuthorized)
        );
    }
}

#[test]
fn r6_a_superseded_delivery_is_never_reopened_beside_the_wake_s_newer_one() {
    // A retired, then the next tick created B while A stayed retired.
    let (retired_wake, first) = retired_repeating();
    let (wake, second) = fire(&retired_wake, "10:10", 0x600);
    assert_ne!(first.delivery_id, second.delivery_id);

    assert_eq!(
        rearm(&wake, &first, &owner(), "2026-12-02T10:11:00Z"),
        refused(WakeRefusal::DeliverySuperseded)
    );
    // B is open, so even a retired-looking copy of it cannot be re-armed into a second one.
    let mut second_retired = second;
    second_retired.state = DeliveryState::Retired {
        attempt: 2,
        reason: TemporaryFailure::MachineNotConnected,
    };
    assert_eq!(
        rearm(&wake, &second_retired, &owner(), "2026-12-02T10:11:00Z"),
        refused(WakeRefusal::DeliveryAlreadyOpen)
    );
}

#[test]
fn a_paused_cancelled_or_expired_wake_has_nothing_re_armed() {
    let (wake, delivery) = retired_repeating();
    for state in [
        WakeState::Paused,
        WakeState::Cancelled,
        WakeState::Finished {
            reason: FinishReason::TimeLimit,
        },
    ] {
        let mut ended = wake.clone();
        ended.state = state;
        assert_eq!(
            rearm(&ended, &delivery, &owner(), "2026-12-02T10:08:00Z"),
            refused(WakeRefusal::InvalidState {
                current: state,
                required: WakeState::Active,
            })
        );
    }
    for now in ["2026-12-02T10:30:00Z", "2026-12-02T11:00:00Z"] {
        assert_eq!(
            rearm(&wake, &delivery, &owner(), now),
            refused(WakeRefusal::WakeExpired),
            "CO2: nothing is delivered at or after the end"
        );
    }
}

#[test]
fn a_completed_one_shot_s_retired_delivery_may_be_re_armed_before_its_end() {
    let one_shot = admitted(
        "creator",
        TimingRule::At {
            at: at("2026-12-02T10:05:00Z"),
        },
        ExpiryRule::None,
        "2026-12-02T10:00:00Z",
    );
    let (mut wake, mut delivery) = fire(&one_shot, "10:05", 0x700);
    assert_eq!(
        wake.state,
        WakeState::Finished {
            reason: FinishReason::Completed
        }
    );
    retire(&mut wake, &mut delivery);

    let (_, rearmed) = rearm(&wake, &delivery, &owner(), "2026-12-02T12:00:00Z").unwrap();

    assert_eq!(rearmed.state, DeliveryState::Pending { next_attempt: 3 });
}

#[test]
fn a_completed_repeating_wake_s_final_retired_delivery_may_be_re_armed_until_its_end() {
    // Every five minutes until 10:10: the 10:05 tick is its last, so firing it completes it.
    let short = admitted(
        "creator",
        every(300),
        until("2026-12-02T10:10:00Z"),
        "2026-12-02T10:00:00Z",
    );
    let (mut wake, mut delivery) = fire(&short, "10:05", 0x900);
    assert_eq!(
        wake.state,
        WakeState::Finished {
            reason: FinishReason::Completed
        },
        "the final tick completes the repeating wake"
    );
    retire(&mut wake, &mut delivery);

    let (wake_after, rearmed) = rearm(&wake, &delivery, &owner(), "2026-12-02T10:09:00Z").unwrap();

    assert_eq!(rearmed.state, DeliveryState::Pending { next_attempt: 3 });
    assert_eq!(
        wake_after.delivery.as_ref().unwrap().view,
        DeliveryView::Undispatched
    );
    for now in ["2026-12-02T10:10:00Z", "2026-12-02T10:15:00Z"] {
        assert_eq!(
            rearm(&wake, &delivery, &owner(), now),
            refused(WakeRefusal::WakeExpired),
            "CO2: nothing is re-armed at or after the end"
        );
    }
}

#[test]
fn only_a_retired_delivery_is_re_armed() {
    let (mut wake, mut delivery) = fire(&repeating("creator"), "10:05", 0x800);
    delivery.state = DeliveryState::Discarded {
        possibly_delivered: false,
    };
    if let Some(link) = wake.delivery.as_mut() {
        link.view = DeliveryView::NotDelivered {
            reason: Some(
                workspace_model::s4a_wake_wire::WakeDeliveryFailureReason::MachineNotConnected,
            ),
        };
    }
    assert_eq!(
        rearm(&wake, &delivery, &owner(), "2026-12-02T10:08:00Z"),
        Err(TransitionError::NotAllowed {
            state: "discarded",
            event: "admin_retry",
        })
    );
}
