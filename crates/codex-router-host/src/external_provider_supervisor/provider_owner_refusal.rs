//! How a session owner's refusal of a delivery reaches its caller.
//!
//! The owner refused before anything was sent. The refusal is settled for the operation as it
//! always was, and the caller gets the public failure. The owner's own busy refusal (an effect
//! or a setting change still in progress) keeps its cause as
//! [`ObservedRunSubmissionError::OwnerBusy`]. Its public failure is `Busy` at the admission
//! stage, the same as an admission that ran out of time, so only this typed cause tells a
//! caller that the run itself was busy.

use std::sync::Arc;

use collaboration_protocol::{
    ConversationOperationFailure, ConversationOperationFailureKind,
    ConversationOperationFailureStage, MessageDelivery, OperationId, ProviderOperationEffect,
    SessionRef,
};
use provider_session_machines::session_owner::{
    RevokeReason, SessionOwnerRefusal, SessionOwnerRejection,
};

use super::super::{ExternalProviderSupervisor, LiveOperation};
use super::{
    DeliveryAdmission, ExactTurnSteer, ProviderOperationCompletion, explicit_steer_refusal,
    owner_failure,
};
use crate::{
    session_owner_calls::InputAcceptance,
    session_owner_door::OwnerDoorError,
    session_owner_notice::{NoticePlacement, NoticeRun},
};

/// Why a submission on an observed run was refused.
#[derive(Clone, Debug)]
pub(crate) enum ObservedRunSubmissionError {
    /// The session's owner refused because the run was busy with an effect or a setting
    /// change in progress: nothing was sent, and the run takes input again once it is done.
    OwnerBusy(ConversationOperationFailure),
    /// Any other refusal or failure.
    Other(ConversationOperationFailure),
}

impl ObservedRunSubmissionError {
    /// The public failure, whichever the cause.
    pub(crate) fn into_failure(self) -> ConversationOperationFailure {
        match self {
            Self::OwnerBusy(failure) | Self::Other(failure) => failure,
        }
    }

    /// The public failure, whichever the cause.
    pub(crate) const fn failure(&self) -> &ConversationOperationFailure {
        match self {
            Self::OwnerBusy(failure) | Self::Other(failure) => failure,
        }
    }

    /// Whether the run itself was busy, so nothing was sent and the same input can wait for
    /// the run's next idle boundary: its owner busy with an effect or a setting change, or an
    /// earlier send on it still in flight (refused at validation). An admission that ran out
    /// of time is also `Busy`, but at the admission stage, and says nothing about the run.
    pub(crate) fn run_was_busy(&self) -> bool {
        match self {
            Self::OwnerBusy(_) => true,
            Self::Other(failure) => {
                failure.kind == ConversationOperationFailureKind::Busy
                    && failure.stage == ConversationOperationFailureStage::Validation
                    && failure.effect == ProviderOperationEffect::None
            }
        }
    }
}

impl From<ConversationOperationFailure> for ObservedRunSubmissionError {
    fn from(failure: ConversationOperationFailure) -> Self {
        Self::Other(failure)
    }
}

/// Whether the owner refused because the run was busy with work of its own.
pub(super) fn owner_was_busy(error: &OwnerDoorError) -> bool {
    matches!(
        error,
        OwnerDoorError::Refused {
            rejection: SessionOwnerRejection::Refused(
                SessionOwnerRefusal::EffectInProgress(_)
                    | SessionOwnerRefusal::SettingEffectInProgress(_)
            ),
            ..
        }
    )
}

/// Settles the operation the owner refused, and answers its caller.
#[expect(
    clippy::result_large_err,
    reason = "Retains the typed conversation failure with its busy cause."
)]
pub(super) fn settle_refused_delivery(
    backend: &ExternalProviderSupervisor,
    admission: DeliveryAdmission,
    can_queue: bool,
    operation: OperationId,
    target: SessionRef,
    live: Arc<LiveOperation>,
    error: OwnerDoorError,
) -> Result<InputAcceptance, ObservedRunSubmissionError> {
    if matches!(admission, DeliveryAdmission::QueueOnRun(_))
        && matches!(
            error,
            OwnerDoorError::Refused {
                rejection: SessionOwnerRejection::Refused(SessionOwnerRefusal::GenerationChanged),
                ..
            }
        )
    {
        backend.drop_reservation(&operation, &live, false);
        return Ok(InputAcceptance::QueuePlanChanged);
    }
    let named_mismatch = match (&error, admission) {
        (
            OwnerDoorError::Refused {
                rejection:
                    SessionOwnerRejection::Refused(SessionOwnerRefusal::NamedSteerTurnChanged {
                        actual,
                    }),
                ..
            },
            DeliveryAdmission::SteerExisting(ExactTurnSteer::Named { .. }),
        ) => Some(*actual),
        _ => None,
    };
    let owner_busy = owner_was_busy(&error);
    let refusal = owner_failure(operation.clone(), target.clone(), error);
    let refusal = if refusal.kind == ConversationOperationFailureKind::CannotSteer
        && matches!(
            admission,
            DeliveryAdmission::SteerExisting(_)
                | DeliveryAdmission::Requested(MessageDelivery::Steer)
                | DeliveryAdmission::Notice(NoticeRun {
                    placement: NoticePlacement::Steer(_),
                    ..
                })
        ) {
        explicit_steer_refusal(refusal, ConversationOperationFailureKind::CannotSteer)
    } else {
        refusal
    };
    if refusal.effect == ProviderOperationEffect::None {
        backend
            .queued_operation_registry()
            .mark_not_submitted(&operation, String::from(refusal.message.clone()));
    }
    let final_failure = refusal.clone();
    backend.spawn_operation(operation, live, async move {
        if can_queue {
            ProviderOperationCompletion::Owned {
                result: Err(final_failure),
                target,
                saved: true,
            }
        } else {
            ProviderOperationCompletion::Failure(final_failure)
        }
    });
    match (named_mismatch, owner_busy) {
        (Some(actual), _) => Ok(InputAcceptance::Unsent {
            reason: Some(RevokeReason::NamedSteerTurnChanged { actual }),
        }),
        (None, true) => Err(ObservedRunSubmissionError::OwnerBusy(refusal)),
        (None, false) => Err(ObservedRunSubmissionError::Other(refusal)),
    }
}

#[cfg(test)]
#[path = "provider_owner_refusal_test.rs"]
mod tests;
