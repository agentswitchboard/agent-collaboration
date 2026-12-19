use super::setup_failure;
use crate::SessionSetupError;
use collaboration_protocol::{OperationEffect, OperationFailureKind};

#[test]
fn a_lost_native_reply_is_uncertain_for_both_new_and_fork() {
    for stage in ["new", "fork"] {
        let failure = setup_failure(stage, SessionSetupError::OutcomeUnknown);
        assert_eq!(failure.stage, stage);
        assert_eq!(failure.kind, OperationFailureKind::Unavailable);
        assert_eq!(failure.effect, OperationEffect::Unknown);
    }
}

#[test]
fn invalid_create_parameters_are_rejected_without_dispatch() {
    let failure = setup_failure("new", SessionSetupError::InvalidParameters);
    assert_eq!(failure.kind, OperationFailureKind::ProtocolViolation);
    assert_eq!(failure.effect, OperationEffect::None);
    assert_eq!(failure.code, Some(-32602));
}
