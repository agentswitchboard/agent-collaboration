#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Durable inbox failures and validation shared by its writers.

use crate::RowCorruption;
use workspace_ids::MessageId;
use workspace_model::Timestamp;

/// The inbox store reports failures to read or change durable custody.
#[derive(Debug, thiserror::Error)]
pub enum InboxStoreError {
    #[error("inbox timestamp {field} is out of range")]
    InvalidTimestamp { field: &'static str },
    #[error("the retained payload does not match its offered inbox family")]
    OfferFamilyMismatch,
    #[error("direct inbox expiry must follow arrival by at most fifteen minutes")]
    InvalidExpiry,
    #[error("inbox storage unavailable")]
    Database(#[from] sqlx::Error),
    #[error("inbox state could not be encoded")]
    Encode(#[from] serde_json::Error),
    #[error("inbox message {message_id} has invalid stored {field}")]
    Corrupt {
        message_id: String,
        field: &'static str,
    },
    #[error("inbox message {message_id} was not {expected}")]
    UnexpectedState {
        message_id: MessageId,
        expected: &'static str,
    },
    #[error("inbox message {message_id} was changed more than once in the same handover batch")]
    DuplicateHandoffChange { message_id: MessageId },
}

impl From<RowCorruption> for InboxStoreError {
    fn from(row: RowCorruption) -> Self {
        Self::Corrupt {
            message_id: row.key,
            field: row.field,
        }
    }
}

pub(super) fn validate_write_timestamp(
    value: i64,
    field: &'static str,
) -> Result<(), InboxStoreError> {
    Timestamp::from_timestamp_millis(value)
        .map(|_| ())
        .ok_or(InboxStoreError::InvalidTimestamp { field })
}

pub(super) fn unexpected(message_id: &MessageId, expected: &'static str) -> InboxStoreError {
    InboxStoreError::UnexpectedState {
        message_id: message_id.clone(),
        expected,
    }
}
