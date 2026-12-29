//! What a settled prompt or steer becomes for the caller that waits on its operation.

use super::{
    ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, ConversationOperationSettlement, NonEmptyText, OperationId,
    ProviderOperationCompletion, ProviderOperationEffect, RemoteEffect, RevokeReason,
    SessionOwnerReply, SessionRef, TurnId, UnresolvedCause, failure, optional_message_text,
    prompt_failure_mapping::{
        permission_rejected_failure, reported_prompt_failure, unsettled_prompt_failure,
    },
    runtime_failure, settings_hold_answer,
};
use crate::external_provider_supervisor::{HarnessConnection, RuntimeBinding};

pub(crate) async fn retained_profile_prompt(
    runtime: &RuntimeBinding,
    sign_ins: Option<u64>,
    operation: OperationId,
    target: SessionRef,
    settled: crate::session_owner_calls::OwnedSettlement,
) -> ProviderOperationCompletion {
    let detail = match &settled.reply {
        SessionOwnerReply::PromptFailed { failure, .. } => runtime
            .profile
            .as_ref()
            .and_then(|profile| profile.take_detail(failure.correlation_id)),
        _ => None,
    };
    let mut completion = retained_prompt(runtime.connection.as_ref(), operation, target, settled);
    if let (
        Some(message),
        ProviderOperationCompletion::Owned {
            result: Err(failure),
            ..
        },
    ) = (detail, &mut completion)
        && let Ok(message) = NonEmptyText::try_from(message)
    {
        failure.message = message;
    }
    if let ProviderOperationCompletion::Owned {
        result: Err(failure),
        ..
    } = &mut completion
    {
        runtime.explain_login_refusal(sign_ins, failure).await;
    }
    completion
}

pub fn retained_prompt(
    connection: &dyn HarnessConnection,
    operation: OperationId,
    target: SessionRef,
    settled: crate::session_owner_calls::OwnedSettlement,
) -> ProviderOperationCompletion {
    let refusal = connection.take_permission_refusal(&operation);
    let result = match settled.reply {
        _ if let Some(cause) = reported_prompt_failure(&settled.reply) => {
            Err(runtime_failure(operation, Some(target.clone()), cause))
        }
        SessionOwnerReply::PromptCompleted { .. } if let Some(refusal) = refusal => Err(
            permission_rejected_failure(&refusal, operation, target.clone()),
        ),
        SessionOwnerReply::PromptCompleted { completion, .. } => {
            match optional_message_text(completion.response) {
                Ok(response) => Ok(ConversationOperationSettlement::PromptCompleted {
                    target: target.clone(),
                    stop_reason: crate::session_owner_storage::stop_reason(&completion.stop_reason),
                    response,
                }),
                Err(()) => Err(failure(
                    ConversationOperationFailureKind::ProtocolViolation,
                    ConversationOperationFailureStage::Settlement,
                    ProviderOperationEffect::Applied,
                    "provider returned invalid prompt output",
                    operation,
                    Some(target.clone()),
                )),
            }
        }
        SessionOwnerReply::SteerStarted { turn, .. } => started_turn(&target, turn, operation),
        SessionOwnerReply::InputFinished {
            remote: RemoteEffect::Applied,
            ..
        } => Ok(ConversationOperationSettlement::Steered {
            target: target.clone(),
            turn_approver: settled.turn_approver,
        }),
        SessionOwnerReply::InputFinished {
            remote: RemoteEffect::None,
            ..
        } => Err(failure(
            ConversationOperationFailureKind::Unavailable,
            ConversationOperationFailureStage::Dispatch,
            ProviderOperationEffect::None,
            "provider input was not submitted",
            operation,
            Some(target.clone()),
        )),
        SessionOwnerReply::PromptCancelUnconfirmed { .. } => Err(failure(
            ConversationOperationFailureKind::OutcomeUnknown,
            ConversationOperationFailureStage::Dispatch,
            ProviderOperationEffect::Unknown,
            &format!(
                "the harness didn't stop the turn, so its outcome is unknown; close the session, then check it and run operation reconcile for {}",
                operation.as_str(),
            ),
            operation,
            Some(target.clone()),
        )),
        SessionOwnerReply::SteerInvalidReply { .. } => Err(failure(
            ConversationOperationFailureKind::ProtocolViolation,
            ConversationOperationFailureStage::Dispatch,
            ProviderOperationEffect::Unknown,
            "provider returned an invalid steering result",
            operation,
            Some(target.clone()),
        )),
        SessionOwnerReply::InputUnsent { reason, .. } => Err(failure(
            match reason {
                provider_session_machines::session_owner::RevokeReason::SkillSelectionChanged => {
                    ConversationOperationFailureKind::InvalidRequest
                }
                provider_session_machines::session_owner::RevokeReason::SettingsUnresolved => {
                    ConversationOperationFailureKind::SettingsUnresolved
                }
                RevokeReason::EarlierSendInFlight { .. } => ConversationOperationFailureKind::Busy,
                RevokeReason::BeingClosed | RevokeReason::QueueClosed | RevokeReason::Closed => {
                    ConversationOperationFailureKind::SessionClosed
                }
                RevokeReason::NoActiveTurn => ConversationOperationFailureKind::NoActiveTurn,
                RevokeReason::NamedSteerRunReplaced => {
                    ConversationOperationFailureKind::StaleGeneration
                }
                RevokeReason::EarlierOutcomeUnknown { .. }
                | RevokeReason::RestoreDidNotActivate
                | RevokeReason::NotLoaded
                | RevokeReason::QueueCancelled
                | RevokeReason::QueueConnectionLost
                | RevokeReason::DeliveryEvidenceUnavailable
                | RevokeReason::RunReplaced
                | RevokeReason::Cancelled
                | RevokeReason::EnqueueExpired
                | RevokeReason::RecordingBehind(_)
                | RevokeReason::ConnectionLost
                | RevokeReason::TurnEnded
                | RevokeReason::NamedSteerTurnChanged { .. }
                | RevokeReason::ProviderSteerRefused
                | RevokeReason::ProviderSteerNeedsPrompt
                | RevokeReason::ProviderWaitsForAnswer => {
                    ConversationOperationFailureKind::Unavailable
                }
            },
            ConversationOperationFailureStage::Dispatch,
            ProviderOperationEffect::None,
            &if reason == RevokeReason::SettingsUnresolved {
                settings_hold_answer(UnresolvedCause::OutcomeUnknown)
            } else {
                reason.display_detail().into_owned()
            },
            operation,
            Some(target.clone()),
        )),
        _ => Err(unsettled_prompt_failure(
            operation,
            &target,
            connection.ended_on_oversized_message(),
        )),
    };
    ProviderOperationCompletion::Owned {
        result,
        target,
        saved: settled.saved,
    }
}

/// The steer arrived and a turn of the agent's own is running. Its id is the one the session's
/// events carry, so the caller can follow that turn to its end.
#[expect(
    clippy::result_large_err,
    reason = "The settlement keeps the operation's typed failure"
)]
fn started_turn(
    target: &SessionRef,
    turn: TurnId,
    operation: OperationId,
) -> Result<ConversationOperationSettlement, ConversationOperationFailure> {
    NonEmptyText::try_from(turn.0.to_string())
        .map(
            |turn_id| ConversationOperationSettlement::SteerStartedTurn {
                target: target.clone(),
                turn_id,
            },
        )
        .map_err(|_| {
            failure(
                ConversationOperationFailureKind::ProtocolViolation,
                ConversationOperationFailureStage::Settlement,
                ProviderOperationEffect::Applied,
                "the steer started a turn whose id cannot be shown",
                operation,
                Some(target.clone()),
            )
        })
}
