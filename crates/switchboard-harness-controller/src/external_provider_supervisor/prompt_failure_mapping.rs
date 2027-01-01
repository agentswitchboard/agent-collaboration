use super::{
    ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, OperationFailureCause, OperationId, ProviderOperationEffect,
    SessionOwnerReply, SessionRef, failure, runtime_failure,
};
use provider_session_machines::session_owner::ProviderWireFailureKind;

const SESSION_NOT_OPEN_ANY_MORE: &str = "nothing was sent: the agent no longer has this session open. Load the session, then send it again";

pub fn permission_rejected_failure(
    refusal: &session_event_model::ExternalProviderApprovalRefusalReason,
    operation: OperationId,
    target: SessionRef,
) -> ConversationOperationFailure {
    failure(
        ConversationOperationFailureKind::PermissionRejected,
        ConversationOperationFailureStage::Settlement,
        ProviderOperationEffect::Applied,
        refusal.message(),
        operation,
        Some(target),
    )
}

pub fn reported_prompt_failure(reply: &SessionOwnerReply) -> Option<OperationFailureCause> {
    match reply {
        SessionOwnerReply::PromptFailed { failure, .. } => {
            let mut failure = *failure;
            // The program has lost the open session, not what it saved of it: the Router
            // loads it again with the next message. A new session would lose the history.
            if failure.kind == ProviderWireFailureKind::SessionNotFound {
                failure.kind = ProviderWireFailureKind::Recognized {
                    explanation: SESSION_NOT_OPEN_ANY_MORE,
                };
            }
            Some(OperationFailureCause::HarnessCoded(failure))
        }
        SessionOwnerReply::PromptCompleted { completion, .. } => {
            match completion.local_cause.as_ref() {
                Some(session_event_model::LocalCause::Other(cause))
                    if cause == "compactionUnconfirmed" =>
                {
                    Some(OperationFailureCause::CompactionUnconfirmed)
                }
                Some(session_event_model::LocalCause::Other(cause))
                    if cause == "outputNotCaptured" =>
                {
                    Some(OperationFailureCause::OutputNotCaptured)
                }
                Some(session_event_model::LocalCause::OutputOverflow) => {
                    Some(OperationFailureCause::PromptOutputLimitExceeded)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

pub fn message_size_failure(oversized: bool) -> Option<OperationFailureCause> {
    oversized.then_some(OperationFailureCause::MessageTooLarge)
}

pub fn unsettled_prompt_failure(
    operation: OperationId,
    target: &SessionRef,
    oversized: bool,
) -> ConversationOperationFailure {
    match message_size_failure(oversized) {
        Some(cause) => runtime_failure(operation, Some(target.clone()), cause),
        None => failure(
            ConversationOperationFailureKind::OutcomeUnknown,
            ConversationOperationFailureStage::Dispatch,
            ProviderOperationEffect::Unknown,
            "provider dispatch outcome is unknown",
            operation,
            Some(target.clone()),
        ),
    }
}
