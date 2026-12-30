use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;
#[derive(Debug, thiserror::Error)]
pub enum BridgeError {
    #[error("Claude bridge unavailable")]
    Unavailable,
    #[error("Claude bridge invalid frame")]
    InvalidFrame,
    #[error("Claude operation outcome unknown")]
    OutcomeUnknown,
    #[error("Claude refused unauthorized full access")]
    Unauthorized,
    #[error("Claude did not restore the saved settings")]
    NotRestored,
    #[error("Claude bridge refused request")]
    Refused,
    #[error("Node 22 or newer is required for the Claude SDK")]
    NodeUnavailable,
    #[error("Claude SDK installation invalid or unsupported")]
    Installation,
}
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Method {
    Initialize,
    #[serde(rename = "session/open")]
    Open,
    #[serde(rename = "session/prompt")]
    Prompt,
    #[serde(rename = "session/steer")]
    Steer,
    #[serde(rename = "session/set_setting")]
    SetSetting,
    #[serde(rename = "session/interrupt")]
    Interrupt,
    #[serde(rename = "session/close")]
    Close,
    #[serde(rename = "session/fork")]
    Fork,
    #[serde(rename = "session/delete")]
    Delete,
    #[serde(rename = "session/rename")]
    Rename,
    #[serde(rename = "session/rewind")]
    Rewind,
    #[serde(rename = "session/side_question")]
    SideQuestion,
    #[serde(rename = "session/approval_response")]
    ApprovalResponse,
}
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
pub enum Notice {
    #[serde(rename = "session/init_observed")]
    Init,
    #[serde(rename = "session/conversation_reset")]
    ConversationReset,
    #[serde(rename = "session/assistant")]
    Assistant,
    #[serde(rename = "session/user")]
    User,
    #[serde(rename = "session/replay")]
    Replay,
    #[serde(rename = "session/partial")]
    Partial,
    #[serde(rename = "session/state_changed")]
    StateChanged,
    #[serde(rename = "session/result")]
    Result,
    #[serde(rename = "session/tool_progress")]
    Progress,
    #[serde(rename = "session/task_event")]
    Task,
    #[serde(rename = "session/compact")]
    Compact,
    #[serde(rename = "session/commands_changed")]
    Commands,
    #[serde(rename = "session/rate_limit")]
    RateLimit,
    #[serde(rename = "session/approval_request")]
    Approval,
    #[serde(rename = "session/question_request")]
    Question,
    #[serde(rename = "session/ask_withdrawn")]
    Withdrawn,
    #[serde(rename = "session/unauthorized_full_access")]
    Unauthorized,
    #[serde(rename = "session/ephemeral_fork_created")]
    ForkCreated,
    #[serde(rename = "session/ephemeral_fork_deleted")]
    ForkDeleted,
    #[serde(rename = "session/ended")]
    Ended,
}
#[derive(Deserialize, Debug)]
pub struct Notification {
    pub method: Notice,
    pub params: Value,
}
impl Notification {
    pub(crate) fn reset_target(&self) -> Option<switchboard_harness_contracts::HarnessSessionId> {
        if self.method != Notice::ConversationReset {
            return None;
        }
        self.params
            .get("newSessionId")?
            .as_str()
            .filter(|id| (1..=4096).contains(&id.len()) && !id.contains('\0'))
            .map(|id| switchboard_harness_contracts::HarnessSessionId(id.to_owned()))
    }
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub(crate) enum Frame {
    Notification(Notification),
    Response {
        id: Uuid,
        ok: bool,
        result: Option<Value>,
        error: Option<Failure>,
    },
}
#[derive(Deserialize)]
pub(crate) struct Failure {
    pub code: String,
}
#[derive(Serialize)]
pub(crate) struct Request {
    pub r#type: &'static str,
    pub id: Uuid,
    pub method: Method,
    pub params: Value,
}
pub type Reply = Result<Value, BridgeError>;

#[cfg(test)]
#[path = "protocol_test.rs"]
mod tests;
