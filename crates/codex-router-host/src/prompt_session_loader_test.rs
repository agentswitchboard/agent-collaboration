#![forbid(unsafe_code)]

use super::*;
use crate::provider_acp_session_loading::{
    ProviderSessionLoadOutcome, ProviderSessionLoadRejection,
};
use collaboration_protocol::DeliveryCorrelationId;
use provider_session_machines::session_owner::RestorePhase;

fn reason(outcome: ProviderSessionLoadOutcome) -> (ConversationOperationFailureKind, String) {
    let failure = load_result(outcome).expect_err("the session is not loaded");
    (failure.kind, failure.reason)
}

#[test]
fn only_a_loaded_session_lets_the_prompt_go_on_and_every_other_end_says_why() {
    use ConversationOperationFailureKind as Kind;
    let correlation_id = DeliveryCorrelationId::try_from("reference-1".to_owned()).unwrap();
    for loaded in [
        ProviderSessionLoadOutcome::Ready,
        ProviderSessionLoadOutcome::AlreadyLoaded,
    ] {
        assert_eq!(load_result(loaded), Ok(()));
    }
    for (outcome, kind, expected) in [
        (
            ProviderSessionLoadOutcome::LiveElsewhere,
            Kind::Unavailable,
            "This session is open in another window or terminal. Close it there and try again.",
        ),
        (
            ProviderSessionLoadOutcome::UnsupportedLoad,
            Kind::UnsupportedCapability,
            "This program cannot load saved sessions. Try again with a version that supports loading.",
        ),
        (
            ProviderSessionLoadOutcome::MissingRecord,
            Kind::NotFound,
            "The Router could not find this saved session. Check the session and try again.",
        ),
        (
            ProviderSessionLoadOutcome::Unavailable {
                phase: RestorePhase::Attempted,
                reason: "the program's own reason".to_owned(),
            },
            Kind::Unavailable,
            "the program's own reason",
        ),
        (
            ProviderSessionLoadOutcome::Rejected {
                phase: RestorePhase::Attempted,
                reason: ProviderSessionLoadRejection::SessionNotFound {
                    code: -32002,
                    correlation_id,
                },
            },
            Kind::ProviderSessionNotFound,
            "the provider no longer knows this session, so start a new session with the same setup (provider code -32002; reference reference-1)",
        ),
    ] {
        assert_eq!(reason(outcome), (kind, expected.to_owned()));
    }
}
