use serde::{Deserialize, Serialize};
use serde_json::Value;
use switchboard_harness_contracts::{ProviderWireFailure, ProviderWireFailureKind};
use uuid::Uuid;
#[derive(Clone, Debug, thiserror::Error)]
pub enum BridgeError {
    #[error("Claude bridge unavailable")]
    Unavailable,
    #[error("Claude bridge invalid frame")]
    InvalidFrame,
    #[error("Claude operation outcome unknown: {0}")]
    OutcomeUnknown(String),
    #[error("Claude refused unauthorized full access: {0}")]
    Unauthorized(String),
    #[error("Claude settings unavailable: {0}")]
    SettingsUnavailable(String),
    #[error("Claude did not restore the saved settings: {0}")]
    NotRestored(String),
    #[error("Claude bridge refused request: {0}")]
    Refused(String),
    #[error("Claude session not found: {0}")]
    SessionNotFound(String),
    #[error("Claude authentication required: {0}")]
    AuthenticationRequired(String),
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
        let target = self
            .params
            .get("newSessionId")
            .and_then(Value::as_str)
            .filter(|id| (1..=4096).contains(&id.len()) && !id.contains('\0'))
            .map(|id| switchboard_harness_contracts::HarnessSessionId(id.to_owned()));
        if target.is_none() {
            warn_bridge("invalid_notification", "invalid conversation reset target");
        }
        target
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
    pub message: Option<String>,
}

impl Failure {
    pub(crate) fn into_error(self) -> BridgeError {
        let message = self
            .message
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(match self.code.as_str() {
                "setting_refused" => "Claude refused the requested setting",
                other => other,
            });
        let detail = sanitized_detail(message, 512);
        warn_bridge(&self.code, &detail);
        match self.code.as_str() {
            "unauthorized_full_access" => BridgeError::Unauthorized(detail),
            "settings_unavailable" => BridgeError::SettingsUnavailable(detail),
            "not_restored" => BridgeError::NotRestored(detail),
            "session_not_found" => BridgeError::SessionNotFound(detail),
            "authentication_required" => BridgeError::AuthenticationRequired(detail),
            "sdk_failure" => BridgeError::OutcomeUnknown(detail),
            _ => BridgeError::Refused(detail),
        }
    }
}

/// Diagnostics cross a process boundary. Never forward a credential-bearing line.
pub(crate) fn sanitized_detail(input: &str, max_bytes: usize) -> String {
    let mut detail = String::new();
    for ch in input.trim().chars() {
        if detail.len() + ch.len_utf8() > max_bytes {
            break;
        }
        if ch != '\0' {
            detail.push(
                if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') {
                    ' '
                } else {
                    ch
                },
            );
        }
    }
    let lower = detail.to_ascii_lowercase();
    if [
        "bearer ",
        "basic ",
        "token=",
        "token:",
        "token\":",
        "secret\":",
        "secret:",
        "authorization",
        "api_key",
        "api-key",
        "api key:",
        "api key=",
        "sk-",
        "oauth_token",
        "access_token",
        "auth_token",
        "password",
        "secret=",
        "cookie:",
        "://",
        "data:text/javascript;base64,",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
    {
        return "[sensitive diagnostic withheld]".into();
    }
    detail
}

pub(crate) fn warn_bridge(code: &str, detail: &str) {
    let correlation_id = Uuid::now_v7();
    tracing::warn!(%correlation_id, code = %sanitized_detail(code, 96), detail = %sanitized_detail(detail, 512), "Claude SDK bridge failure");
}

pub(crate) fn wire_failure(
    kind: ProviderWireFailureKind,
    code: i64,
    detail: &str,
) -> ProviderWireFailure {
    let correlation_id = Uuid::now_v7();
    tracing::warn!(%correlation_id, code, ?kind, detail = %sanitized_detail(detail, 512), "Claude provider failure");
    ProviderWireFailure {
        kind,
        code,
        correlation_id,
    }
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
