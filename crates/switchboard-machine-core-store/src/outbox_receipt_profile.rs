//! Body-free outbox data retained after a request ends or central answers it.
use crate::{OutboxAccepted, OutboxRequestStatus, OutboxWriteTarget, StoredSenderOutcome};
use serde::{Deserialize, Serialize};
use workspace_ids::RequestId;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AnsweredWrite {
    pub(crate) request_id: RequestId,
    pub(crate) target: OutboxWriteTarget,
    /// A resubmit must still name the original target and content.
    #[serde(deserialize_with = "decode_content_digest")]
    pub(crate) content_digest: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) delivery_outcome: Option<StoredSenderOutcome>,
}

fn decode_content_digest<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<String, D::Error> {
    let value = String::deserialize(decoder)?;
    if value.len() != 128
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err(serde::de::Error::custom(
            "outbox content digest must be 128 lowercase hex characters",
        ));
    }
    Ok(value)
}

impl AnsweredWrite {
    pub(crate) fn matches_delivery_receipt(&self, status: &OutboxRequestStatus) -> bool {
        self.delivery_outcome.as_ref().is_none_or(|notice| {
            self.request_id == notice.request_id
                && matches!(self.target, OutboxWriteTarget::Session { .. })
                && matches!(status, OutboxRequestStatus::Answered(OutboxAccepted::SendMessage { message_id }) if *message_id == notice.message_id)
        })
    }
}
