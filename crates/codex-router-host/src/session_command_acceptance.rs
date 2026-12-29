use super::{
    AgentTurn, CommandRefusalCode, OwnerTurnId, SessionTurn, StopOutcome, TurnEnding, command_turn,
};
use crate::session_owner_calls::InputAcceptance;
use collaboration_protocol::ConversationOperationFailure;
use provider_session_machines::session_owner::LastLiveTurn;
use session_event_model::{LocalCause, StopReason, TurnOutcome};

#[cfg(test)]
#[path = "session_command_adapter_test.rs"]
mod tests;

/// How a prompt's admission ended, before the hub places its message.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Taken {
    Into(OwnerTurnId),
    /// The provider started a new turn instead (R65); its id is read from the owner after.
    ProviderStarted,
    AgentSignInRequired,
    NotNow(CommandRefusalCode),
    Refused(CommandRefusalCode),
    Lost,
}

pub(super) fn taken(
    named: OwnerTurnId,
    placement: Result<Option<InputAcceptance>, ConversationOperationFailure>,
) -> Taken {
    use collaboration_protocol::ProviderOperationEffect;
    match placement {
        Ok(Some(InputAcceptance::Started | InputAcceptance::Steered { .. })) => Taken::Into(named),
        Ok(Some(InputAcceptance::ProviderStarted)) => Taken::ProviderStarted,
        Ok(Some(InputAcceptance::Unsent { reason })) => unsent_reason(reason),
        // The owner may still act, including when the operation was already on record.
        Ok(
            None
            | Some(
                InputAcceptance::QueuePlanChanged
                | InputAcceptance::Queued
                | InputAcceptance::Unknown,
            ),
        ) => Taken::Lost,
        Err(failure) => match failure.effect {
            ProviderOperationEffect::None => unsent_failure(failure.kind),
            ProviderOperationEffect::Applied | ProviderOperationEffect::Unknown => Taken::Lost,
        },
    }
}

fn unsent_reason(reason: Option<provider_session_machines::session_owner::RevokeReason>) -> Taken {
    use CommandRefusalCode as Code;
    use provider_session_machines::session_owner::RevokeReason as Reason;
    match reason {
        None => Taken::NotNow(Code::TurnRunning),
        // Its turn runs on, waiting for the answer to one of its own asks.
        Some(Reason::ProviderWaitsForAnswer) => Taken::NotNow(Code::TurnRunning),
        Some(Reason::RecordingBehind(_)) => Taken::NotNow(Code::RecordingBehind),
        Some(Reason::NotLoaded | Reason::RestoreDidNotActivate) => {
            Taken::NotNow(Code::HistoryNotRestored)
        }
        Some(
            Reason::EarlierOutcomeUnknown { .. }
            | Reason::EarlierSendInFlight { .. }
            | Reason::BeingClosed
            | Reason::RunReplaced
            | Reason::NamedSteerRunReplaced
            | Reason::QueueClosed
            | Reason::QueueConnectionLost
            | Reason::ConnectionLost
            | Reason::Closed
            | Reason::EnqueueExpired
            | Reason::DeliveryEvidenceUnavailable
            | Reason::SettingsUnresolved,
        ) => Taken::NotNow(Code::SessionStateChanged),
        Some(Reason::SkillSelectionChanged) => Taken::Refused(Code::ContentUnsupported),
        Some(Reason::Cancelled | Reason::QueueCancelled) => {
            Taken::Refused(Code::SessionStateChanged)
        }
        Some(Reason::TurnEnded | Reason::NamedSteerTurnChanged { .. } | Reason::NoActiveTurn) => {
            Taken::Refused(Code::TurnEnded)
        }
        Some(Reason::ProviderSteerRefused | Reason::ProviderSteerNeedsPrompt) => {
            Taken::Refused(Code::SteerUnsupported)
        }
    }
}

fn unsent_failure(kind: collaboration_protocol::ConversationOperationFailureKind) -> Taken {
    use CommandRefusalCode as Code;
    use collaboration_protocol::ConversationOperationFailureKind as Kind;
    match kind {
        Kind::SessionClosed => Taken::NotNow(Code::SessionClosed),
        Kind::SessionArchived => Taken::NotNow(Code::SessionArchived),
        Kind::Busy => Taken::NotNow(Code::TurnRunning),
        Kind::NotFound | Kind::ProviderSessionNotFound => Taken::NotNow(Code::HistoryNotRestored),
        Kind::Overloaded
        | Kind::SettingsUnresolved
        | Kind::StaleGeneration
        | Kind::Unavailable
        | Kind::ProtocolViolation
        | Kind::OutcomeUnknown => Taken::NotNow(Code::SessionStateChanged),
        Kind::AuthenticationRequired => Taken::AgentSignInRequired,
        Kind::CrossWorkspaceDelegateDenied
        | Kind::MachineOwnerNotMember
        | Kind::CreatorNotAllowed
        | Kind::DefaultNotAllowed
        | Kind::NoAllowedWorkspace
        | Kind::NotAuthorized
        | Kind::PermissionRejected => Taken::Refused(Code::PermissionWithdrawn),
        Kind::Ambiguous
        | Kind::LegacySettingsSection
        | Kind::InvalidRequest
        | Kind::InvalidSetting
        | Kind::UnsupportedCapability
        | Kind::ProviderRejected => Taken::Refused(Code::ContentUnsupported),
        Kind::CannotSteer => Taken::Refused(Code::SteerUnsupported),
        Kind::NoActiveTurn => Taken::Refused(Code::NoRunningTurn),
    }
}

pub(super) fn agent_turn(turn: SessionTurn) -> AgentTurn {
    match turn {
        SessionTurn::Idle => AgentTurn::Idle,
        SessionTurn::Running { turn } => {
            command_turn(turn).map_or(AgentTurn::Idle, AgentTurn::Running)
        }
        SessionTurn::Cancelling { turn } => {
            command_turn(turn).map_or(AgentTurn::Idle, AgentTurn::Stopping)
        }
    }
}

/// How the owner's last turn ended, for the queue behind it. The Router's own output limit
/// also cancels a turn, and is nobody's stop. Any other end of a turn that was being
/// cancelled counts as stopped, however the agent answered (D37).
pub(super) fn ending_of(ended: &LastLiveTurn) -> TurnEnding {
    match &ended.outcome {
        TurnOutcome::Ended {
            local_cause: Some(LocalCause::OutputOverflow),
            ..
        } => TurnEnding::Failed,
        _ if ended.cancel_requested => TurnEnding::Cancelled,
        TurnOutcome::Ended {
            stop_reason: StopReason::Cancelled,
            ..
        } => TurnEnding::Cancelled,
        TurnOutcome::Ended { .. } => TurnEnding::Finished,
        TurnOutcome::Lost { .. } => TurnEnding::Failed,
    }
}

/// What the owner's refusal to cancel `target` means, from the turn it has now.
pub(super) fn refused_stop(now: Option<SessionTurn>, target: OwnerTurnId) -> StopOutcome {
    if now == Some(SessionTurn::Cancelling { turn: target }) {
        StopOutcome::AlreadyStopping
    } else {
        StopOutcome::TurnAlreadyEnded
    }
}
