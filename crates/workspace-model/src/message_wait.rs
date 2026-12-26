//! Evidence about a handover, separate from the delivery receipt.
use crate::{Timestamp, central_mail::MessageStatus};
use serde::{Deserialize, Serialize};
use workspace_ids::MessageId;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MessageWaitReason {
    NoWayIn,
    NotOpen,
    WaitingForApproval,
    Busy,
}

impl MessageWaitReason {
    #[must_use]
    pub fn explanation(self) -> &'static str {
        match self {
            Self::NoWayIn => {
                "the Router can't reach this chat from outside; it sees the message when it reads its inbox"
            }
            Self::NotOpen => "the session is not open",
            Self::WaitingForApproval => "the session waits for an approval or a sign-in",
            Self::Busy => "the session can't take it right now",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageWait {
    pub reason: MessageWaitReason,
    pub observed_at: Timestamp,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageWaitReport {
    pub message_id: MessageId,
    pub reason: MessageWaitReason,
    pub observed_at: Timestamp,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MessageStatusDetail {
    pub status: MessageStatus,
    pub wait: Option<MessageWait>,
    pub cutoff: Timestamp,
}
