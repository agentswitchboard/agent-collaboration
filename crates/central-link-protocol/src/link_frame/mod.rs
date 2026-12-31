//! Shared direction and validation failures for machine-link frames.
use crate::CorrelationId;

/// The receiving end of a machine-link frame.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameDirection {
    ToCentral,
    ToRouter,
}

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("Mac vocabulary {reader} cannot receive this call (requires {required})")]
    VocabularyTooOld { required: u16, reader: u16 },
    #[error("invalid link JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{field} does not match the operation's request-id policy")]
    RequestIdPolicy { field: &'static str },
    #[error("batch must contain 1 to 64 writes with distinct correlation IDs")]
    InvalidBatch,
    #[error("receipts must contain 1 to 64 items")]
    InvalidReceiptBatch,
    #[error("offer does not carry the time left required by its kind")]
    InvalidOffer,
    #[error("frame is not allowed in this direction")]
    WrongDirection,
    #[error("encoded Central link frame exceeds the egress budget ({bytes} bytes)")]
    EgressTooBig { bytes: usize },
    #[error("unregistered typed link call")]
    UnknownTypedCall { correlation_id: CorrelationId },
}
