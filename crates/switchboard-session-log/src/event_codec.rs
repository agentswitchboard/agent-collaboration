//! How a saved event names its format version and encoding, and how it is read back (R41, R50).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use switchboard_session_payloads::{Item, ItemId, SessionEventEncoding, TurnId};

use crate::command_events::CommandEvent;

/// The event format this Router writes.
pub const SESSION_LOG_FORMAT_VERSION: u32 = 1;

/// The one encoding this Router writes, named as DEL-11's read contract names it.
pub const PLAIN_JSON_ENCODING: &str = plain_json_name(SessionEventEncoding::PlainJson);

const fn plain_json_name(encoding: SessionEventEncoding) -> &'static str {
    match encoding {
        SessionEventEncoding::PlainJson => "plainJson",
    }
}

/// What one saved event says. Items are DEL-11's typed items; the rest are the log's own kinds.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum SessionLogEventPayload {
    /// A turn was admitted.
    TurnStarted { turn_id: TurnId },
    /// A turn ended as the agent reported.
    TurnEnded {
        turn_id: TurnId,
        outcome: TurnEndOutcome,
    },
    /// A turn left open across a Router restart (R40).
    TurnInterrupted { turn_id: TurnId },
    /// An item was opened; its body is the item as first seen.
    ItemOpened { item: Item },
    /// An item finished; the event carries the whole item (R34).
    ItemFinished { item: Item },
    /// An item already finished was corrected; the event carries its new whole body.
    ItemCorrected { item: Item },
    /// An item left open across a restart, with its last saved text (R40).
    ItemInterrupted { item: Item },
    /// A wait for an approval opened (R49): our private reference, its turn and item only.
    ApprovalWaitOpened {
        private_ref: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<TurnId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item_id: Option<ItemId>,
    },
    /// A wait closed locally, or was closed by restart repair: the same private reference,
    /// turn and item its open named, and the local state (R49).
    ApprovalWaitClosed {
        private_ref: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        turn_id: Option<TurnId>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item_id: Option<ItemId>,
        local_state: WaitCloseState,
    },
    /// A load's replay refilled the interrupted turns from this one on (R40, A13).
    Refilled {
        from_turn_id: TurnId,
        refilled_items: u32,
    },
    /// One of a command's receipt events (D33, R80): never a message, never searched.
    Command { command: CommandEvent },
    /// The Router's own title for the session (R75): its one lasting owner.
    TitleChanged { title: String },
    AccountStateChanged {
        payload: Box<switchboard_session_payloads::session_account::AccountStateChangedPayload>,
    },
    /// A new session forked from this one (R76): its Router-made key and history, and the
    /// user message it was cut at, if any.
    Forked {
        actor: workspace_ids::PersonId,
        child_session_key: String,
        child_history_id: String,
        /// The agent's own session id for the new session.
        child_session_id: String,
        /// Central's id for the new session, registered before this event (R76).
        central_session_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cut_item_id: Option<ItemId>,
    },
}

impl SessionLogEventPayload {
    /// The stored `event_kind` text, equal to the body's `kind` tag.
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::TurnStarted { .. } => "turnStarted",
            Self::TurnEnded { .. } => "turnEnded",
            Self::TurnInterrupted { .. } => "turnInterrupted",
            Self::ItemOpened { .. } => "itemOpened",
            Self::ItemFinished { .. } => "itemFinished",
            Self::ItemCorrected { .. } => "itemCorrected",
            Self::ItemInterrupted { .. } => "itemInterrupted",
            Self::ApprovalWaitOpened { .. } => "approvalWaitOpened",
            Self::ApprovalWaitClosed { .. } => "approvalWaitClosed",
            Self::Refilled { .. } => "refilled",
            Self::Command { .. } => "command",
            Self::TitleChanged { .. } => "titleChanged",
            Self::AccountStateChanged { .. } => "accountStateChanged",
            Self::Forked { .. } => "forked",
        }
    }

    /// Whether this is a receipt-kind event (R80): a command's receipt, or the fork record,
    /// shown to a reader who may only read as a step with no content.
    #[must_use]
    pub const fn is_receipt(&self) -> bool {
        matches!(self, Self::Command { .. } | Self::Forked { .. })
    }

    #[must_use]
    pub fn item(&self) -> Option<&Item> {
        match self {
            Self::ItemOpened { item }
            | Self::ItemFinished { item }
            | Self::ItemCorrected { item }
            | Self::ItemInterrupted { item } => Some(item),
            _ => None,
        }
    }

    #[must_use]
    pub fn turn_id(&self) -> Option<&TurnId> {
        match self {
            Self::TurnStarted { turn_id }
            | Self::TurnEnded { turn_id, .. }
            | Self::TurnInterrupted { turn_id }
            | Self::Refilled {
                from_turn_id: turn_id,
                ..
            } => Some(turn_id),
            Self::ApprovalWaitOpened { turn_id, .. } | Self::ApprovalWaitClosed { turn_id, .. } => {
                turn_id.as_ref()
            }
            Self::ItemOpened { item }
            | Self::ItemFinished { item }
            | Self::ItemCorrected { item }
            | Self::ItemInterrupted { item } => item.turn.as_ref(),
            Self::Command {
                command:
                    CommandEvent::Placed { turn_id, .. }
                    | CommandEvent::Claimed {
                        turn_id: Some(turn_id),
                        ..
                    },
            } => Some(turn_id),
            Self::Command { .. }
            | Self::AccountStateChanged { .. }
            | Self::TitleChanged { .. }
            | Self::Forked { .. } => None,
        }
    }

    #[must_use]
    pub fn item_id(&self) -> Option<&ItemId> {
        match self {
            Self::ApprovalWaitOpened { item_id, .. } | Self::ApprovalWaitClosed { item_id, .. } => {
                item_id.as_ref()
            }
            other => other.item().map(|item| &item.id),
        }
    }
}

/// How a turn ended, as the log records it.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TurnEndOutcome {
    /// The agent reported the turn's end.
    Ended,
    /// The turn's end could not be observed, or the agent was lost.
    Lost,
}

/// How an approval wait closed in the log.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WaitCloseState {
    /// The Router saw the wait end.
    Closed,
    /// Restart repair closed a wait from an earlier run; nothing was restored or decided.
    Interrupted,
}

/// One saved event as read back: how it was written, what caused it, and what it says.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionLogEventRecord {
    pub format_version: u32,
    /// The encoding the body was saved in.
    pub encoding: String,
    /// R50: the causing command's request id; empty in M3 when no command caused it.
    pub request_id: String,
    pub payload: SessionLogEventPayload,
}

/// An event body ready to save.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EncodedSessionLogEvent {
    pub format_version: u32,
    pub encoding: &'static str,
    pub event_kind: &'static str,
    pub body: String,
}

#[derive(Debug, thiserror::Error)]
pub enum SessionLogDecodeError {
    #[error("the saved event names format version {0}, which this Router does not read")]
    UnknownFormatVersion(i64),
    #[error("the saved event names encoding {0:?}, which this Router does not read")]
    UnknownEncoding(String),
    #[error("the saved event's body does not read as its format: {0}")]
    Body(serde_json::Error),
    #[error("the saved event's kind column {column:?} disagrees with its body {body:?}")]
    KindMismatch { column: String, body: &'static str },
}

/// Turns a stored body in another encoding into the plain JSON of the same format version.
pub type SessionLogBodyDecoder = fn(&str) -> Result<String, SessionLogDecodeError>;

/// The format versions and encodings this Router reads. Production reads version 1 in plain
/// JSON; a later Router adds encodings here without rewriting anything saved (R41).
#[derive(Clone)]
pub struct SessionLogCodec {
    extra_encodings: BTreeMap<&'static str, SessionLogBodyDecoder>,
}

impl Default for SessionLogCodec {
    fn default() -> Self {
        Self::production()
    }
}

impl SessionLogCodec {
    #[must_use]
    pub fn production() -> Self {
        Self {
            extra_encodings: BTreeMap::new(),
        }
    }

    /// Reads one more encoding beside plain JSON. Used by a later Router, and by the
    /// compatibility check with a synthetic encoding.
    #[must_use]
    pub fn with_encoding(mut self, name: &'static str, decoder: SessionLogBodyDecoder) -> Self {
        self.extra_encodings.insert(name, decoder);
        self
    }

    pub fn encode(
        payload: &SessionLogEventPayload,
    ) -> Result<EncodedSessionLogEvent, SessionLogDecodeError> {
        Ok(EncodedSessionLogEvent {
            format_version: SESSION_LOG_FORMAT_VERSION,
            encoding: PLAIN_JSON_ENCODING,
            event_kind: payload.kind(),
            body: serde_json::to_string(payload).map_err(SessionLogDecodeError::Body)?,
        })
    }

    pub fn decode(
        &self,
        format_version: i64,
        encoding: &str,
        event_kind: &str,
        request_id: String,
        body: &str,
    ) -> Result<SessionLogEventRecord, SessionLogDecodeError> {
        if format_version != i64::from(SESSION_LOG_FORMAT_VERSION) {
            return Err(SessionLogDecodeError::UnknownFormatVersion(format_version));
        }
        let payload: SessionLogEventPayload = if encoding == PLAIN_JSON_ENCODING {
            serde_json::from_str(body).map_err(SessionLogDecodeError::Body)?
        } else if let Some(decoder) = self.extra_encodings.get(encoding) {
            serde_json::from_str(&decoder(body)?).map_err(SessionLogDecodeError::Body)?
        } else {
            return Err(SessionLogDecodeError::UnknownEncoding(encoding.to_owned()));
        };
        if payload.kind() != event_kind {
            return Err(SessionLogDecodeError::KindMismatch {
                column: event_kind.to_owned(),
                body: payload.kind(),
            });
        }
        Ok(SessionLogEventRecord {
            format_version: SESSION_LOG_FORMAT_VERSION,
            encoding: encoding.to_owned(),
            request_id,
            payload,
        })
    }
}

#[cfg(test)]
#[path = "event_codec_test.rs"]
mod tests;
