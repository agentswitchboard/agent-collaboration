//! Commands that drive a session (M4): prompts by the three verbs, queue changes that name
//! their entry, an interrupt of one named turn, rename and fork. Each carries its sender's
//! request id, so a repeat returns the saved answer and never acts twice (R60).

use std::num::{NonZeroU32, NonZeroU64};

use switchboard_session_payloads::{ItemId, TurnId};
use workspace_ids::{HistoryId, RequestId, SessionReadAddress};

use crate::object_reader::{wire_enum, wire_object};
use crate::read_contract_version::ReadContractVersion;

/// The largest encoded prompt one command call carries (A22); a larger prompt is sent in
/// pieces through a stage.
pub const INLINE_PROMPT_MAX_BYTES: usize = 384 * 1024;

wire_object! {
    /// One command for one session, from one sender, under one request id.
    pub struct CommandRequest {
        #[serde(default, skip_serializing_if="Option::is_none")]
        pub side_lease_id: Option<workspace_ids::SideLeaseId>,
        pub address: SessionReadAddress,
        pub read_version: ReadContractVersion,
        /// Made by the sender before it sends; one per send (D44).
        pub request_id: RequestId,
        /// The sending screen's own row id for the message, shown and never addressed (D44).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub display_alias: Option<String>,
        /// This sender's prompt order, from 1, when the action is a prompt (R69).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub sender_sequence: Option<NonZeroU64>,
        /// When the request stops being admissible, on the sender's UTC milliseconds.
        pub expires_at_ms: u64,
        pub action: CommandAction,
    }
}

wire_enum! {
    /// What the command asks the session to do.
    pub enum CommandAction {
        CompactSession,
        CloseSession,
        ReopenSession,
        ArchiveSession,
        /// Start a turn if idle, steer the running turn if one runs (R74, daemon-gateway-tui
        /// D20). Never queued unless asked.
        AutoPrompt { parts: Vec<PromptPart>, settings: PromptSettings },
        /// Start a turn only if the session is still as the request names it (R64).
        ExplicitStart {
            parts: Vec<PromptPart>,
            settings: PromptSettings,
            expected_idle_state: ExpectedIdleState,
        },
        /// Put text into the named running turn, or refuse (R65).
        ExplicitSteer { parts: Vec<PromptPart>, target_turn_id: TurnId },
        /// Put a prompt in the waiting list (R66).
        QueuePrompt { parts: Vec<PromptPart>, settings: PromptSettings },
        /// Release and deliver one waiting entry now (R66, R67).
        SendQueuedNow { target_request_id: RequestId, expected_version: NonZeroU32 },
        /// Delete one waiting entry before it is claimed (R67).
        DeleteQueued { target_request_id: RequestId, expected_version: NonZeroU32 },
        /// Take one waiting entry back to the composer (R67).
        PullBackQueued { target_request_id: RequestId, expected_version: NonZeroU32 },
        /// Let every paused entry run again (D35, D37).
        ResumeQueue,
        /// Stop the named turn only (R68).
        InterruptTurn { target_turn_id: TurnId },
        /// Set the Router's own title for the session (R75).
        RenameSession { title: String },
        /// Fork the session at a user message, or whole (R76).
        ForkSession {
            #[serde(default, skip_serializing_if = "Option::is_none")]
            cut_item_id: Option<ItemId>,
        },
        /// Undo, redo or revert to a message: refused in M4 (R77).
        RewindSession,
    }
}

wire_enum! {
    /// One part of a prompt, in order.
    pub enum PromptPart {
        Attachment {attachment_id:switchboard_session_payloads::AttachmentId},
        Text { text: String },
    }
}

wire_object! {
    /// The settings chosen for a prompt, where the request named them (R80).
    pub struct PromptSettings {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub mode: Option<String>,
    }
}

wire_object! {
    /// The idle state the sender saw, which an explicit start names (R64, A21).
    pub struct ExpectedIdleState {
        pub history_id: HistoryId,
        /// The newest saved event number the sender saw.
        pub last_event_number: u64,
        /// The last turn the sender saw, if any.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub last_turn_id: Option<TurnId>,
        /// When the sender read that state, on the sender's UTC milliseconds.
        pub issued_at_ms: u64,
    }
}

impl PromptSettings {
    /// No model or mode named.
    #[must_use]
    pub const fn unchanged() -> Self {
        Self {
            model: None,
            mode: None,
        }
    }
}
