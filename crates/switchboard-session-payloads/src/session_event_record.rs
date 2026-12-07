//! The envelope of one saved session event: how to read it, what caused it, and what it says.

use crate::object_reader::{wire_enum, wire_object, wire_string_enum};
use crate::session_item::Item;

wire_object! {
    /// One saved event of a session's log.
    pub struct SessionEventRecord {
        /// The event format this record was written in.
        pub format_version: u32,
        /// How the event's body is encoded.
        pub encoding: SessionEventEncoding,
        /// The request id of the command that caused this event. Always present; empty
        /// when no reader command caused it, which is every event in M3.
        pub request_id: String,
        pub payload: SessionEventPayload,
    }
}

wire_string_enum! {
    pub enum SessionEventEncoding {
        PlainJson,
    }
}

wire_enum! {
    /// What a saved event says. The session log adds its own event kinds beside these.
    pub enum SessionEventPayload {
        /// An item's whole body at this event.
        Item { item: Item },
    }
}
