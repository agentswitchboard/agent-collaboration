//! What a command's receipt events say (D33, R80, M19, M21). Each is a numbered event in the
//! session's log, carrying its request id in the event's own `request_id`, with no place among
//! the messages and no search entry. A received or queued receipt holds the complete prompt as
//! admitted, so the waiting list is rebuilt from the events alone.

use serde::{Deserialize, Serialize};
use switchboard_session_payloads::{
    CommandReceiptState, CommandRefusalCode, ItemId, LargeBodyRef, Sha256Hex, StageId, TurnId,
    WaitingReason, session_client::AttachmentMediaType,
};
use workspace_ids::{PersonId, RequestId, TicketSigningKeyId, WorkspaceId};

/// The complete prompt as admitted (R80): every part in order, the verb as resolved and the
/// settings chosen for it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AdmittedPrompt {
    pub verb: PromptVerb,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    pub parts: Vec<AdmittedPart>,
    /// The sending screen's own row id (D44).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_alias: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender_sequence: Option<u64>,
    pub expires_at_ms: u64,
}

/// The verb a prompt was sent with, and for `auto` what it resolved to (R74).
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PromptVerb {
    /// Start a turn; `auto` says the sender sent `auto` and the session was idle.
    Start { auto: bool },
    /// Steer the named turn; `auto` says the sender sent `auto` and this turn was running.
    Steer { turn_id: TurnId, auto: bool },
    /// Wait in the queue (R66).
    Queue,
}

/// One part of an admitted prompt.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AdmittedPart {
    Attachment {
        attachment_id: switchboard_session_payloads::AttachmentId,
        media_type: String,
        name: String,
        bytes: u64,
    },
    Text {
        text: String,
    },
    /// A body kept in the log's body store (R78), with a small preview.
    ByReference {
        body_ref: LargeBodyRef,
        preview: String,
    },
}

/// What a command asked for, as its receipt records it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum ReceiptAction {
    Compact,
    Close,
    Reopen,
    Archive,
    Prompt {
        prompt: AdmittedPrompt,
    },
    QueueChange {
        target_request_id: RequestId,
        expected_version: u32,
        change: QueueChangeKind,
    },
    ResumeQueue,
    Interrupt {
        turn_id: TurnId,
    },
    Rename {
        title: String,
    },
    Fork {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cut_item_id: Option<ItemId>,
    },
}

/// Which queue change a command asked for (R67).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QueueChangeKind {
    Delete,
    PullBack,
    SendNow,
}

/// What a receipt says of its command: who sent it, what it asked, and its content's digest.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommandReceipt {
    pub sender: PersonId,
    pub content_sha256: Sha256Hex,
    pub action: ReceiptAction,
}

/// The authority a queued prompt's sender was admitted under (R70), kept with its receipt so
/// the check at effect still has it after a restart (D35). Identifiers and counters only: no
/// ticket, bearer or secret is ever kept.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueuedAuthority {
    pub person_id: PersonId,
    /// `None` for the verified local owner without a workspace ticket.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<QueuedTicket>,
    pub workspaces: Vec<QueuedWorkspace>,
}

/// The ticket-wide values a queued prompt's ticket was admitted at.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueuedTicket {
    pub organization_revision: i64,
    pub person_revision: i64,
    /// The signing key's id (`kid`), never the key or the ticket.
    pub signing_key_id: TicketSigningKeyId,
    pub expires_at_ms: u64,
}

/// One workspace's values a queued prompt was admitted at.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QueuedWorkspace {
    pub workspace_id: WorkspaceId,
    pub workspace_auth_epoch: u64,
    pub allowance_generation: u64,
}

/// How a waiting entry stands when it is queued or changed.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WaitingState {
    Queued,
    Paused,
}

/// Why every waiting entry was paused.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QueuePauseReason {
    /// The person stopped the turn (D37).
    UserInterrupt,
    SessionClosed,
    /// The Router restarted (D35).
    Restart,
    /// Central could not be asked whether the sender may still drive (R70).
    AuthorityUnavailable,
    ConfirmationNeeded,
    /// The session could not send and has no pending turn to wake the queue.
    AgentUnavailable,
}

impl QueuePauseReason {
    #[must_use]
    pub const fn waiting_reason(self) -> Option<WaitingReason> {
        match self {
            Self::UserInterrupt => Some(WaitingReason::Stopped),
            Self::SessionClosed => Some(WaitingReason::SessionClosed),
            Self::Restart => Some(WaitingReason::Restarted),
            Self::AgentUnavailable => Some(WaitingReason::AgentGone),
            // An incomplete feed can recover automatically. Only the owner knows which.
            Self::AuthorityUnavailable => None,
            Self::ConfirmationNeeded => Some(WaitingReason::ConfirmNeeded),
        }
    }
}

/// How one waiting entry left or changed (R67).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WaitingEntryChange {
    Held {
        reason: WaitingReason,
    },
    Cancelled,
    PulledBack,
    /// Read old logs only. The request deadline limits arrival, never time in the queue.
    Expired,
    /// Released to run now; it stays waiting until claimed.
    Released,
}

/// How a claimed command ended.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CommandEndOutcome {
    /// It did what it asked: a stop sent, a title set, a fork registered.
    Done,
    /// Nothing reached the agent (R79's hash mismatch, a refused restore, an agent refusal
    /// before any effect).
    FailedBeforeEffect { reason: CommandRefusalCode },
}

/// Why a stage ended before it was admitted (R62).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RetiredStageEnd {
    Stop,
    Cancel,
    Expiry,
    RestartSweep,
    StatusQuestion,
}

/// A command's receipt event payloads, nested in the log's event payload.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum CommandEvent {
    /// Admitted; it acts at once (R61).
    Received {
        receipt: CommandReceipt,
    },
    /// Admitted into the waiting list (R66).
    Queued {
        receipt: CommandReceipt,
        queue_order: u32,
        state: WaitingState,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        waiting_reason: Option<WaitingReason>,
        /// The sender's admitted authority, for the check at effect after a restart.
        authority: QueuedAuthority,
    },
    /// The exclusive claim and the turn's admission identity, flushed before the agent is
    /// called (R61).
    Claimed {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<TurnId>,
        admission_id: String,
    },
    /// The session confirmed nothing was sent. Restore the original queued prompt.
    HandedBack {
        queue_order: u32,
        entry_version: u32,
        reason: CommandRefusalCode,
    },
    /// The agent took the prompt; the user message is placed in the same save (R71, R78).
    Placed {
        turn_id: TurnId,
        item_id: ItemId,
    },
    /// The agent's first output carrying the request id (R62).
    SeenAtAgent,
    Ended {
        outcome: CommandEndOutcome,
    },
    /// Refused with the reason, for a sender who may drive (R62).
    Refused {
        sender: PersonId,
        content_sha256: Sha256Hex,
        reason: CommandRefusalCode,
    },
    /// One waiting entry changed (R67).
    EntryChanged {
        target_request_id: RequestId,
        change: WaitingEntryChange,
    },
    /// Every waiting entry paused (D35, D37, R70).
    QueuePaused {
        reason: QueuePauseReason,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        waiting_reason: Option<WaitingReason>,
    },
    /// Every paused entry resumed.
    QueueResumed,
    /// "Request X retired, not admitted" (R62): final.
    Retired {
        sender: PersonId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stage_id: Option<StageId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stage_end: Option<RetiredStageEnd>,
        router_run_id: String,
        confirmed_through: u64,
    },
}

impl CommandEvent {
    /// The stored `event_kind` text.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Received { .. } => "commandReceived",
            Self::Queued { .. } => "commandQueued",
            Self::Claimed { .. } => "commandClaimed",
            Self::HandedBack { .. } => "commandHandedBack",
            Self::Placed { .. } => "commandPlaced",
            Self::SeenAtAgent => "commandSeenAtAgent",
            Self::Ended { .. } => "commandEnded",
            Self::Refused { .. } => "commandRefused",
            Self::EntryChanged { .. } => "commandEntryChanged",
            Self::QueuePaused { .. } => "commandQueuePaused",
            Self::QueueResumed => "commandQueueResumed",
            Self::Retired { .. } => "commandRetired",
        }
    }

    /// The receipt state this event gives its own request.
    #[must_use]
    pub const fn own_state(&self) -> Option<CommandReceiptState> {
        Some(match self {
            Self::Received { .. } => CommandReceiptState::Received,
            Self::Queued {
                state: WaitingState::Queued,
                ..
            }
            | Self::HandedBack { .. } => CommandReceiptState::Queued,
            Self::Queued {
                state: WaitingState::Paused,
                ..
            } => CommandReceiptState::Paused,
            Self::Claimed { .. } => CommandReceiptState::Claimed,
            Self::Placed { .. } => CommandReceiptState::Placed,
            Self::SeenAtAgent => CommandReceiptState::SeenAtAgent,
            Self::Ended {
                outcome: CommandEndOutcome::Done,
            } => CommandReceiptState::Ended,
            Self::Ended {
                outcome: CommandEndOutcome::FailedBeforeEffect { .. },
            } => CommandReceiptState::FailedBeforeEffect,
            Self::Refused { .. } => CommandReceiptState::Refused,
            Self::Retired { .. } => CommandReceiptState::Retired,
            Self::EntryChanged { .. } | Self::QueuePaused { .. } | Self::QueueResumed => {
                return None;
            }
        })
    }

    /// Whether this event opens a request's record, so no record may exist before it. A
    /// refusal may open a record or end one.
    #[must_use]
    pub const fn opens_record(&self) -> bool {
        matches!(
            self,
            Self::Received { .. } | Self::Queued { .. } | Self::Retired { .. }
        )
    }

    /// The state a waiting entry's own receipt reads after `change`.
    #[must_use]
    pub const fn entry_state(change: WaitingEntryChange) -> CommandReceiptState {
        match change {
            WaitingEntryChange::Held {
                reason: WaitingReason::MayHaveBeenSent,
            } => CommandReceiptState::Claimed,
            WaitingEntryChange::Held { .. } => CommandReceiptState::Paused,
            WaitingEntryChange::Cancelled => CommandReceiptState::Cancelled,
            WaitingEntryChange::PulledBack => CommandReceiptState::PulledBack,
            WaitingEntryChange::Expired => CommandReceiptState::Expired,
            WaitingEntryChange::Released => CommandReceiptState::Queued,
        }
    }
}

impl AdmittedPart {
    #[must_use]
    pub fn preview_line(&self) -> String {
        match self {
            Self::Text { text } => text.clone(),
            Self::ByReference { preview, .. } => preview.clone(),
            Self::Attachment {
                media_type,
                name,
                bytes,
                ..
            } => {
                let kind = if media_type == AttachmentMediaType::Pdf.as_str() {
                    "PDF"
                } else {
                    "image"
                };
                let tenths = bytes.saturating_add(50_000) / 100_000;
                let size = if *bytes < 1_000_000 {
                    let kb = ((bytes + 500) / 1000).max(1);
                    format!("{kb} KB")
                } else {
                    format!("{}.{} MB", tenths / 10, tenths % 10)
                };
                format!("[{kind}: {name}, {size}]")
            }
        }
    }
}
