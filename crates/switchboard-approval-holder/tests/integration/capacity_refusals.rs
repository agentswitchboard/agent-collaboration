use approval_request_protocol::{HolderStopCause, RegisterRunReply};
use state_machine_core::{StateMachine, TransitionError};
use switchboard_approval_holder::waiting_request::{LocalNegative, ProviderReply, WaitState};
use switchboard_run_gate::CallAttempt;

use super::fixtures::{Mac, RESPONDER, RequestEffect, RequestEvent, RequestMachine, try_publish};

#[test]
fn provider_take_back_releases_before_and_after_wait_not_saved_permit() {
    assert_wait_not_saved_withdrawal(RequestEvent::ProviderWithdrew {
        responder: RESPONDER,
    });
}

#[test]
fn provider_disconnect_releases_before_and_after_wait_not_saved_permit() {
    assert_wait_not_saved_withdrawal(RequestEvent::LocalStop {
        cause: HolderStopCause::ProviderConnectionLost,
    });
}

fn assert_wait_not_saved_withdrawal(withdraw: RequestEvent) {
    for permitted in [false, true] {
        // Arrange
        let mut mac = Mac::new();
        mac.wait = WaitState::wait_not_saved(RESPONDER);
        mac.welcome(1);
        mac.registered(1, RegisterRunReply::Registered {});
        let negative = ProviderReply::LocalNegative(LocalNegative::WaitNotSaved);
        let permit = RequestEvent::TakeFinalPermit {
            responder: RESPONDER,
            reply: negative.clone(),
        };
        let start = RequestEvent::StartWrite {
            responder: RESPONDER,
            reply: negative.clone(),
        };
        if permitted {
            assert!(mac.wait_event(permit.clone()).is_empty());
        }
        assert_eq!(mac.wait.claimed_reply(), Some((&RESPONDER, &negative)));

        // Act
        let released = mac.wait_event(withdraw.clone());

        // Assert
        assert_eq!(
            released,
            [RequestEffect::ReleaseBinding {
                responder: RESPONDER
            }]
        );
        assert!(mac.wait.may_be_forgotten());
        assert!(mac.wait.claimed_reply().is_none());
        for event in [permit, start, withdraw.clone()] {
            assert_eq!(
                RequestMachine::transition(&mac.wait, event),
                Err(TransitionError::Stale)
            );
        }
        assert_eq!(
            try_publish(&mac.wait, &mac.gate, CallAttempt::new(1)),
            Err(TransitionError::Stale)
        );
    }
}
