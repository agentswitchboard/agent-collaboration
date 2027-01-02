//! The envelope of one saved session event: how to read it, what caused it, and what it says.

use serde::{Deserialize, Deserializer, Serialize};

use crate::TurnId;
use crate::command_receipt::CommandReceiptStatus;
use crate::object_reader::{deserialize_object, wire_enum, wire_string_enum};
use crate::session_item::Item;

/// One saved event of a session's log.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SessionEventRecord {
    /// The event format this record was written in.
    // The explicit range gives plain validators the same u32 ceiling as the reader.
    #[schemars(range(min = 0, max = u32::MAX))]
    pub format_version: u32,
    /// How the event's body is encoded.
    pub encoding: SessionEventEncoding,
    /// The request id of the command that caused this event. Always present; empty
    /// when no command caused it.
    pub request_id: String,
    pub payload: SessionEventPayload,
}

impl<'de> Deserialize<'de> for SessionEventRecord {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Wire {
            format_version: u32,
            encoding: SessionEventEncoding,
            request_id: String,
            payload: SessionEventPayload,
        }

        let Wire {
            format_version,
            encoding,
            request_id,
            payload,
        } = deserialize_object(deserializer)?;
        Ok(Self {
            format_version,
            encoding,
            request_id,
            payload,
        })
    }
}

wire_string_enum! {
    pub enum SessionEventEncoding {
        PlainJson,
    }
}

wire_string_enum! {
    #[derive(Copy)]
    pub enum TurnState { Running, Ended, Interrupted }
}

wire_string_enum! {
    #[derive(Copy)]
    pub enum TurnOutcome { Lost }
}

wire_enum! {
    /// What a saved event says. The session log adds its own event kinds beside these.
    pub enum SessionEventPayload {
        /// An item's whole body at this event. Boxed so a receipt step does not carry an
        /// item's size.
        Item { item: Box<Item> },
        /// A command's receipt event, as a reader who may only read sees it: a numbered step
        /// with no content, so the numbers stay continuous (R80).
        ReceiptStep,
        /// A command's receipt event, as a reader who may drive the session sees it (R71).
        ReceiptStatus { status: CommandReceiptStatus },
        /// The Router's own title for the session changed (R75).
        TitleChanged { title: String },
        AccountStateChanged { payload: Box<crate::session_account::AccountStateChangedPayload> },
        /// The saved turn boundary. A normal end has no outcome field.
        TurnChanged {
            turn_id: TurnId,
            state: TurnState,
            #[serde(default, skip_serializing_if = "Option::is_none")]
            outcome: Option<TurnOutcome>,
        },
        /// Re-read the authorized approvals list. A wait need not belong to a turn.
        ApprovalsChanged {
            #[serde(default, skip_serializing_if = "Option::is_none")]
            turn_id: Option<TurnId>,
        },
    }
}
