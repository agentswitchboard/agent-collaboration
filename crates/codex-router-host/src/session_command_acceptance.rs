use super::{CommandRefusalCode, OwnerTurnId};
use crate::session_owner_calls::InputAcceptance;
use collaboration_protocol::ConversationOperationFailure;

#[cfg(test)]
#[path = "session_command_adapter_test.rs"]
mod tests;

/// How a prompt's admission ended, before the hub places its message.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Taken {
    Into(OwnerTurnId),
    /// The provider started a new turn instead (R65); its id is read from the owner after.
    ProviderStarted,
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
        Some(Reason::RecordingBehind(_)) => Taken::NotNow(Code::RecordingBehind),
        Some(Reason::NotLoaded | Reason::RestoreDidNotActivate) => {
            Taken::NotNow(Code::HistoryNotRestored)
        }
        Some(
            Reason::EarlierOutcomeUnknown { .. }
            | Reason::EarlierSendInFlight { .. }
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
        Kind::Busy => Taken::NotNow(Code::TurnRunning),
        Kind::NotFound | Kind::ProviderSessionNotFound => Taken::NotNow(Code::HistoryNotRestored),
        Kind::Overloaded
        | Kind::SettingsUnresolved
        | Kind::StaleGeneration
        | Kind::Unavailable
        | Kind::ProtocolViolation
        | Kind::OutcomeUnknown => Taken::NotNow(Code::SessionStateChanged),
        Kind::CrossWorkspaceDelegateDenied
        | Kind::MachineOwnerNotMember
        | Kind::CreatorNotAllowed
        | Kind::DefaultNotAllowed
        | Kind::NoAllowedWorkspace
        | Kind::AuthenticationRequired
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
