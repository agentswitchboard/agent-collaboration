use super::{
    ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, OperationFailureCause, OperationId, ProviderOperationEffect,
    SessionOwnerReply, SessionRef, failure, runtime_failure,
};
pub(super) fn permission_rejected_failure(
    refusal: &session_event_model::ExternalProviderApprovalRefusalReason,
    operation: OperationId,
    target: SessionRef,
) -> ConversationOperationFailure {
    let denial = refusal.permission_denial();
    let message = match denial {
        Some(denial) => format!("{}; {denial}", refusal.message()),
        None => refusal.message().to_owned(),
    };
    let mut rejected = failure(
        ConversationOperationFailureKind::PermissionRejected,
        ConversationOperationFailureStage::Settlement,
        ProviderOperationEffect::Applied,
        within_failure_message_limit(&message),
        operation,
        Some(target),
    );
    rejected.permission_denial = denial.cloned();
    rejected
}

/// The longest prefix of `message` a failure message holds, on a character
/// boundary.
pub(super) fn within_failure_message_limit(message: &str) -> &str {
    const MAX_FAILURE_MESSAGE_BYTES: usize = 4096;
    let end = message.floor_char_boundary(MAX_FAILURE_MESSAGE_BYTES);
    message.get(..end).unwrap_or(message)
}

pub(super) fn reported_prompt_failure(reply: &SessionOwnerReply) -> Option<OperationFailureCause> {
    match reply {
        SessionOwnerReply::PromptFailed { failure, .. } => {
            Some(OperationFailureCause::HarnessCoded(*failure))
        }
        SessionOwnerReply::PromptCompleted { completion, .. } => {
            match completion.local_cause.as_ref() {
                Some(session_event_model::LocalCause::Other(cause))
                    if cause == "compactionUnconfirmed" =>
                {
                    Some(OperationFailureCause::CompactionUnconfirmed)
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

pub(super) fn message_size_failure(oversized: bool) -> Option<OperationFailureCause> {
    oversized.then_some(OperationFailureCause::MessageTooLarge)
}

pub(super) fn unsettled_prompt_failure(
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
