//! Why the Router refused a Central-backed tool's request before Central decided anything.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::admission_refusal::{MessageCallerRefusal, MessageFrontRefusal};
use crate::removed_field::RemovedField;

/// Why the Router refused before Central decided anything.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum LinkRefusal {
    LinkBusy,
    SendWindowElapsed,
    RunNotRegistered,
    /// Central could not be reached and nothing was sent.
    CentralUnavailable,
    /// The calling session is not registered with Central on this Mac, so nothing was sent.
    SessionNotAdmitted,
    /// The outbox could not store the write, so nothing was kept.
    OutboxUnavailable,
    /// The request ID names a different stored write.
    RequestIdConflict,
    /// The link would not frame the request.
    InvalidRequest {
        reason: InvalidRequestReason,
    },
    /// The input names a field this tool no longer accepts.
    RemovedInput {
        field: RemovedField,
    },
    /// The input does not match the tool's schema.
    InvalidArguments,
    /// The calling session could not be admitted on this Mac.
    Caller {
        reason: MessageCallerRefusal,
    },
    /// The Router's link to Central is not running for this call.
    RouterNotReady {
        state: MessageFrontRefusal,
    },
    /// The Router's clock could not stamp a fresh write ID, so nothing was sent.
    RequestIdUnavailable,
}

/// The link's reason for not framing a request, as a closed public code.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum InvalidRequestReason {
    MalformedFrame,
    RequestIdPolicy { field: String },
    InvalidBatch,
    InvalidReceiptBatch,
    InvalidOffer,
    WrongDirection,
    TooLargeToSend,
    UnknownTypedCall,
    UnmeasurableWrite,
    UnstampedMessageRequired,
    InvalidSendTime,
}

#[cfg(test)]
#[path = "link_refusal_test.rs"]
mod tests;
