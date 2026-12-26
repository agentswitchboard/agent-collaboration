//! The plain values the command owner's steps hand each other: a new prompt and what it asks,
//! a prompt about to be handed on and what came of it, a named waiting-entry change, a prompt
//! sent in pieces, and the refusal answers. This module holds no `CommandCore` method and
//! depends on none, so the modules that add steps to `CommandCore` can share these values
//! without depending on each other.

use switchboard_session_calls::{
    BeginStageRequest, CommandEnding, CommandNextMove, ExpectedIdleState, StageEndReason,
};
use switchboard_session_log::{
    AdmittedPart, AdmittedPrompt, CommandEvent, CommandReceipt, QueueChangeKind, QueuePauseReason,
    RetiredStageEnd, SessionLogEventPayload, SessionLogKey,
};
use switchboard_session_payloads::text_size_bounds::{
    MESSAGE_TEXT_HEAD, MESSAGE_TEXT_TAIL, bounded_head_and_tail, full_size,
};
use switchboard_session_payloads::{BoundedText, CommandRefusalCode, Sha256Hex, StageId, TurnId};
use switchboard_session_read_service::ReleaseFence;
use workspace_ids::{PersonId, RequestId};

/// What the sender asked a prompt to do.
pub(crate) enum PromptAsk {
    Auto,
    Start(ExpectedIdleState),
    Steer(switchboard_session_payloads::TurnId),
    Queue,
}

/// A new prompt, admitted and checked for order, about to be decided.
pub(crate) struct NewPrompt {
    pub(crate) closed_count: u64,
    pub(crate) request_id: String,
    pub(crate) digest: Sha256Hex,
    pub(crate) ask: PromptAsk,
    pub(crate) parts: Vec<AdmittedPart>,
    pub(crate) model: Option<String>,
    pub(crate) mode: Option<String>,
    pub(crate) display_alias: Option<String>,
    pub(crate) sender_sequence: Option<u64>,
    pub(crate) expires_at_ms: u64,
    pub(crate) encoded_bytes: usize,
}

/// The bytes a waiting prompt holds in the waiting list: a body kept by reference counts
/// whole, not its preview (R66, A20).
pub(crate) fn entry_bytes(parts: &[AdmittedPart]) -> usize {
    parts
        .iter()
        .map(|part| match part {
            AdmittedPart::Attachment { .. } => 0,
            AdmittedPart::Text { text } => text.len(),
            AdmittedPart::ByReference { body_ref, .. } => {
                usize::try_from(body_ref.full_bytes.get()).unwrap_or(usize::MAX)
            }
        })
        .fold(0, usize::saturating_add)
}

#[derive(Clone, Copy)]
pub(crate) enum QueueTrigger<'a> {
    Next,
    Named(&'a str),
    TurnEnded(&'a TurnId),
}

pub(crate) enum DeliveryOrigin<'a> {
    Immediate(&'a CommandReceipt, &'a ReleaseFence),
    Waiting {
        authority: &'a switchboard_session_log::QueuedAuthority,
        record_refusal: Option<CommandRefusalCode>,
        order: u32,
        version: u32,
        /// A fresh read may clear each transient condition once for this entry.
        retried: &'a [CommandRefusalCode],
    },
}

/// One prompt about to be handed on.
pub(crate) struct Delivery<'a> {
    pub(crate) log_key: SessionLogKey,
    pub(crate) request_id: String,
    pub(crate) sender: PersonId,
    pub(crate) prompt: AdmittedPrompt,
    pub(crate) origin: DeliveryOrigin<'a>,
}

/// Who the agent is told sent `delivery` (Lead ruling B2): the local owner only when the
/// sender was admitted without a workspace ticket, which only the local owner can be
/// (`authorize_session_for`); a sender under a ticket is a person, never shown as the owner.
pub(crate) fn command_sender(delivery: &Delivery<'_>) -> crate::command_ports::CommandSender {
    let ticketed = match delivery.origin {
        DeliveryOrigin::Immediate(_, fence) => fence.ticket.is_some(),
        DeliveryOrigin::Waiting { authority, .. } => authority.ticket.is_some(),
    };
    if ticketed {
        crate::command_ports::CommandSender::Person(delivery.sender.clone())
    } else {
        crate::command_ports::CommandSender::LocalOwner
    }
}

/// What came of a delivery attempt, for the owner's queue and its answer.
pub(crate) enum Delivered {
    AgentUnavailable,
    HandBackOwed(Vec<SessionLogEventPayload>),
    TextUnreadable,
    Hold {
        reason: switchboard_session_payloads::WaitingReason,
        hand_back: Option<CommandRefusalCode>,
    },
    Answered(CommandEnding),
    /// Nothing was sent and the entry waits again. `paused` is the queue pause saved with it.
    HandedBack {
        reason: CommandRefusalCode,
        paused: Option<QueuePauseReason>,
    },
    /// Only changed rights pause the queue. An incomplete feed just waits for ready.
    PauseForAuthority {
        saved: bool,
        retry_after: Option<u64>,
    },
}

/// The text a user message's item shows, and its body reference when it is kept by one.
pub(crate) fn message_text(
    parts: &[AdmittedPart],
    delivered_text: &str,
) -> (
    BoundedText,
    Option<switchboard_session_payloads::LargeBodyRef>,
) {
    let bound = |text: &str| bounded_head_and_tail(text, MESSAGE_TEXT_HEAD, MESSAGE_TEXT_TAIL);
    let files = parts
        .iter()
        .filter(|part| matches!(part, AdmittedPart::Attachment { .. }))
        .map(AdmittedPart::preview_line)
        .collect::<Vec<_>>();
    let Some(reference) = parts.iter().find_map(|part| match part {
        AdmittedPart::ByReference { body_ref, .. } => Some(body_ref),
        AdmittedPart::Text { .. } | AdmittedPart::Attachment { .. } => None,
    }) else {
        if files.is_empty() {
            return (bound(delivered_text), None);
        }
        return (
            bound(&format!("{delivered_text}\n{}", files.join("\n"))),
            None,
        );
    };
    // A staged preview can be the file name. Only a strict prefix represents cut text.
    if !files.is_empty() {
        let text = parts
            .iter()
            .map(AdmittedPart::preview_line)
            .collect::<Vec<_>>()
            .join("\n");
        return (bound(&text), Some(reference.clone()));
    }
    let preview: String = parts
        .iter()
        .map(|part| match part {
            AdmittedPart::Attachment { .. } => "",
            AdmittedPart::Text { text } => text.as_str(),
            AdmittedPart::ByReference { preview, .. } => preview.as_str(),
        })
        .collect();
    let bounded = if delivered_text.len() > preview.len() && delivered_text.starts_with(&preview) {
        let kept = bound(&preview);
        BoundedText::cut(kept.text(), full_size(delivered_text)).unwrap_or(kept)
    } else {
        BoundedText::whole(preview)
    };
    (bounded, Some(reference.clone()))
}

pub(crate) fn command(command: CommandEvent) -> SessionLogEventPayload {
    SessionLogEventPayload::Command { command }
}

pub(crate) trait SteerAnswer {
    fn into_steer_if(self, steered: bool) -> Self;
}

impl SteerAnswer for CommandEnding {
    /// A placement into the named running turn is a steer; anything else is reported as the
    /// new turn it really was (R65).
    fn into_steer_if(self, steered: bool) -> Self {
        match self {
            Self::Started {
                event_number,
                turn_id,
                item_id,
            } if steered => Self::Steered {
                event_number,
                turn_id,
                item_id,
            },
            other => other,
        }
    }
}

/// A change that names one waiting entry and the version the sender saw (R67).
pub(crate) struct EntryChange {
    pub(crate) target: RequestId,
    pub(crate) expected_version: u32,
    pub(crate) change: QueueChangeKind,
}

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
        | CommandRefusalCode::ForkUnavailable
        | CommandRefusalCode::RequestRetired
        | CommandRefusalCode::RequestExpired
        | CommandRefusalCode::StageRetired
        | CommandRefusalCode::StageMismatch => CommandNextMove::NewRequestId,
        CommandRefusalCode::OutOfOrder => CommandNextMove::SendMissingFirst,
        CommandRefusalCode::VersionMismatch | CommandRefusalCode::UnknownEntry => {
            CommandNextMove::RefreshAndResend
        }
        CommandRefusalCode::QueueFull
        | CommandRefusalCode::SessionClosed
        | CommandRefusalCode::SessionArchived
        | CommandRefusalCode::PermissionWithdrawn
        | CommandRefusalCode::ForkRefused
        | CommandRefusalCode::ForkUnsupported
        | CommandRefusalCode::CompactUnsupported
        | CommandRefusalCode::SessionEnded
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

/// How much of a body kept by reference its user message shows (R78).
pub(crate) const PREVIEW_BYTES: usize = 256;

/// One prompt being sent in pieces.
pub(crate) struct Stage {
    pub(crate) stage_id: StageId,
    pub(crate) request_id: String,
    pub(crate) sender: PersonId,
    pub(crate) manifest: BeginStageRequest,
    pub(crate) digest: Sha256Hex,
    pub(crate) body: Vec<u8>,
    pub(crate) expires_at_ms: u64,
    pub(crate) retired: Option<RetiredStageEnd>,
}

impl Stage {
    pub(crate) fn request_id(&self) -> &str {
        &self.request_id
    }

    pub(crate) fn stage_id(&self) -> &StageId {
        &self.stage_id
    }

    pub(crate) fn retire(&mut self, end: RetiredStageEnd) {
        self.retired.get_or_insert(end);
    }

    pub(crate) fn received_bytes(&self) -> u64 {
        u64::try_from(self.body.len()).unwrap_or(u64::MAX)
    }

    pub(crate) fn expires_at_ms(&self) -> u64 {
        self.expires_at_ms
    }

    pub(crate) fn digest(&self) -> Sha256Hex {
        self.digest.clone()
    }
}

/// Why a piece or a stage call was refused.
pub(crate) enum StageRefusal {
    /// The stage is not this caller's, or is gone: retired, cancelled, expired or finalized.
    Retired,
    /// The piece is out of order, too large, or past the manifest's length.
    BadPiece,
}

pub(crate) const fn stage_end_reason(end: RetiredStageEnd) -> StageEndReason {
    match end {
        RetiredStageEnd::Stop => StageEndReason::Stop,
        RetiredStageEnd::Cancel => StageEndReason::Cancel,
        RetiredStageEnd::Expiry => StageEndReason::Expiry,
        RetiredStageEnd::RestartSweep => StageEndReason::RestartSweep,
        RetiredStageEnd::StatusQuestion => StageEndReason::StatusQuestion,
    }
}
