//! How a command for a caller who may drive is refused: with the reason and the next move
//! (R64, R65, R73), recorded as a minimal "refused" receipt when the disk can write (R62), and
//! answered unrecorded when it cannot (R60, D41).

use switchboard_session_calls::{CommandEnding, CommandNextMove};
use switchboard_session_log::{CommandEvent, SessionLogEventPayload};
use switchboard_session_payloads::{CommandRefusalCode, Sha256Hex};
use workspace_ids::PersonId;

use crate::command_core::{Admitted, CommandCore};

/// What the sender can do next after `reason`.
#[must_use]
pub const fn next_move(reason: CommandRefusalCode) -> CommandNextMove {
    match reason {
        CommandRefusalCode::StateExpired | CommandRefusalCode::SessionStateChanged => {
            CommandNextMove::RefreshAndResend
        }
        CommandRefusalCode::TurnRunning => CommandNextMove::SteerOrQueue,
        CommandRefusalCode::NoRunningTurn
        | CommandRefusalCode::TurnEnded
        | CommandRefusalCode::TurnAlreadyEnded => CommandNextMove::SendNewPrompt,
        CommandRefusalCode::SteerUnsupported => CommandNextMove::QueuePrompt,
        CommandRefusalCode::RecordingBehind | CommandRefusalCode::StopNotSettled => {
            CommandNextMove::AskAgainLater
        }
        CommandRefusalCode::PromptTooLarge => CommandNextMove::SendInPieces,
        CommandRefusalCode::RequestIdConflict
        | CommandRefusalCode::RequestRetired
        | CommandRefusalCode::RequestExpired
        | CommandRefusalCode::StageRetired
        | CommandRefusalCode::StageMismatch => CommandNextMove::NewRequestId,
        CommandRefusalCode::OutOfOrder => CommandNextMove::SendMissingFirst,
        CommandRefusalCode::VersionMismatch | CommandRefusalCode::UnknownEntry => {
            CommandNextMove::RefreshAndResend
        }
        CommandRefusalCode::QueueFull
        | CommandRefusalCode::PermissionWithdrawn
        | CommandRefusalCode::ForkUnsupported
        | CommandRefusalCode::RewindUnsupported
        | CommandRefusalCode::EmptyTitle
        | CommandRefusalCode::AgentRenameUnsupported
        | CommandRefusalCode::ContentUnsupported
        | CommandRefusalCode::HistoryNotRestored
        | CommandRefusalCode::BodyHashMismatch => CommandNextMove::Nothing,
    }
}

/// A refusal answer that is not recorded.
#[must_use]
pub fn unrecorded(reason: CommandRefusalCode) -> CommandEnding {
    CommandEnding::Refused {
        reason,
        next: next_move(reason),
        event_number: None,
        expected_sequence: None,
    }
}

impl CommandCore {
    /// Records the refusal of a new request and answers it; when the refusal cannot be
    /// flushed it is answered but not recorded (R60, D41).
    pub(crate) async fn refuse(
        &self,
        admitted: &Admitted,
        request_id: &str,
        content_sha256: &Sha256Hex,
        reason: CommandRefusalCode,
    ) -> CommandEnding {
        let event_number = self
            .save(
                &admitted.log_key,
                request_id,
                vec![refused_event(&admitted.person, content_sha256, reason)],
            )
            .await
            .ok()
            .and_then(|numbers| numbers.last().copied());
        CommandEnding::Refused {
            reason,
            next: next_move(reason),
            event_number,
            expected_sequence: None,
        }
    }
}

pub(crate) fn refused_event(
    sender: &PersonId,
    content_sha256: &Sha256Hex,
    reason: CommandRefusalCode,
) -> SessionLogEventPayload {
    SessionLogEventPayload::Command {
        command: CommandEvent::Refused {
            sender: sender.clone(),
            content_sha256: content_sha256.clone(),
            reason,
        },
    }
}
