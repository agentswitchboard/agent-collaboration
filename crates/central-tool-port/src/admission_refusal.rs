//! Why a call could not be admitted on this Mac: the caller could not be attributed to a
//! session, or the Router's link to Central is not running.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The message unit maps the executor's refusal at the generation admission gate into this vocabulary.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MessageFrontRefusal {
    AwaitingFirstRead,
    NotEnrolled,
    EnrollmentEnded,
    MetadataUnreadable,
    Starting,
    Restarting,
    EnrollmentMismatch,
    ShuttingDown,
    CouldNotStart,
}

/// The local admission owner reports why a message call could not be attributed to a session.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MessageCallerRefusal {
    CallerRequired,
    SessionClosed,
    UnknownSession,
    AmbiguousSession,
    CouldNotTell,
}
