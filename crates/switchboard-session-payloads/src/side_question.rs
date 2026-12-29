//! Results of one inline question. No question or answer enters the parent's history.
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SideQuestionRefusalReason {
    NotOfferedByAgent,
    ChatNotLoaded,
    Busy,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SideQuestionFailureReason {
    TimedOut,
    Cancelled,
    EndedUnknown,
    ProviderFailed,
}
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "outcome", rename_all = "camelCase", deny_unknown_fields)]
pub enum SideQuestionReply {
    Answered { text: String },
    Running,
    Refused { reason: SideQuestionRefusalReason },
    Failed { reason: SideQuestionFailureReason },
}

pub enum SideQuestionAction {
    Ask(String),
    Cancel,
    Status,
}
