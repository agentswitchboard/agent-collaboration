//! Translation between the unstable auto-review notice, custody, and the native assessment event.
use approval_request_protocol::{
    Label, Location, OfferedOption, OfferedOptionId, OfferedOptions, OptionEffect, OptionLifetime,
    ToolInput, ToolKind, ToolRequestOffer, ToolRequestOfferFields,
};
use collaboration_protocol::CodexGeneration;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

pub(crate) const COMPLETED: &str = "item/autoApprovalReview/completed";

pub struct GuardianApprovalCommand {
    pub generation: CodexGeneration,
    pub thread_id: String,
    pub turn_id: String,
    pub review_id: String,
    pub action_summary: String,
    pub event: Value,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all(serialize = "snake_case", deserialize = "camelCase"))]
enum CommandSource {
    Shell,
    UnifiedExec,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all(serialize = "snake_case", deserialize = "camelCase"))]
enum NetworkProtocol {
    Http,
    Https,
    Socks5Tcp,
    Socks5Udp,
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "type",
    rename_all(serialize = "snake_case", deserialize = "camelCase"),
    rename_all_fields(deserialize = "camelCase")
)]
enum ReviewedAction {
    Command {
        source: CommandSource,
        command: String,
        cwd: String,
    },
    Execve {
        source: CommandSource,
        program: String,
        argv: Vec<String>,
        cwd: String,
    },
    WriteStdin {
        approval_id: String,
        process_id: String,
        stdin: String,
        cwd: String,
    },
    ApplyPatch {
        cwd: String,
        files: Vec<String>,
    },
    NetworkAccess {
        target: String,
        host: String,
        protocol: NetworkProtocol,
        port: u16,
    },
    McpToolCall {
        server: String,
        tool_name: String,
        connector_id: Option<String>,
        connector_name: Option<String>,
        tool_title: Option<String>,
    },
    RequestPermissions {
        reason: Option<String>,
        permissions: PermissionProfile,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all(deserialize = "camelCase"))]
struct PermissionProfile {
    #[serde(skip_serializing_if = "Option::is_none")]
    network: Option<NetworkPermissions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    file_system: Option<FilePermissions>,
}
#[derive(Deserialize, Serialize)]
struct NetworkPermissions {
    enabled: Option<bool>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all(deserialize = "camelCase"))]
struct FilePermissions {
    entries: Option<Vec<FileEntry>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    glob_scan_max_depth: Option<std::num::NonZeroUsize>,
    #[serde(skip_serializing)]
    read: Option<Vec<String>>,
    #[serde(skip_serializing)]
    write: Option<Vec<String>>,
}

#[derive(Deserialize, Serialize)]
struct FileEntry {
    path: FilePath,
    access: Access,
}
#[derive(Deserialize, Serialize, Copy, Clone)]
#[serde(rename_all = "lowercase")]
enum Access {
    Read,
    Write,
    Deny,
}
#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum FilePath {
    Path { path: String },
    GlobPattern { pattern: String },
    Special { value: SpecialPath },
}
#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum SpecialPath {
    Root,
    Minimal,
    ProjectRoots {
        subpath: Option<String>,
    },
    Tmpdir,
    SlashTmp,
    Unknown {
        path: String,
        subpath: Option<String>,
    },
}

impl FilePermissions {
    fn normalize(&mut self) {
        if self.entries.is_none() {
            let mut entries = Vec::new();
            for (paths, access) in [
                (self.read.take(), Access::Read),
                (self.write.take(), Access::Write),
            ] {
                entries.extend(paths.into_iter().flatten().map(|path| FileEntry {
                    path: FilePath::Path { path },
                    access,
                }));
            }
            self.entries = Some(entries);
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReviewDetails {
    rationale: Option<String>,
    risk_level: Option<String>,
    user_authorization: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct GuardianDeniedReview {
    pub thread_id: String,
    pub turn_id: String,
    pub review_id: String,
    pub target_item_id: Option<String>,
    #[serde(default)]
    started_at_ms: i64,
    completed_at_ms: Option<i64>,
    review: ReviewDetails,
    action: ReviewedAction,
    #[serde(skip)]
    stdin_cwd_uri: Option<url::Url>,
}

fn stdin_working_directory_uri(cwd: &str) -> Option<url::Url> {
    if cwd.starts_with("file://")
        && let Ok(uri) = url::Url::parse(cwd)
        && uri.scheme() == "file"
    {
        return Some(uri);
    }
    url::Url::from_file_path(std::path::Path::new(cwd)).ok()
}

pub(crate) fn parse_denied_review(message: &Value) -> Option<GuardianDeniedReview> {
    if message.get("method")?.as_str()? != COMPLETED
        || message.get("id").is_some_and(|id| !id.is_null())
    {
        return None;
    }
    let params = message.get("params")?;
    if params.pointer("/review/status")?.as_str()? != "denied" {
        return None;
    }
    let Ok(mut denied) = GuardianDeniedReview::deserialize(params) else {
        tracing::warn!("ignoring malformed or unknown Codex denied action");
        return None;
    };
    if [&denied.thread_id, &denied.turn_id, &denied.review_id]
        .iter()
        .any(|id| id.trim().is_empty())
    {
        tracing::warn!("ignoring Codex denial without review identity");
        return None;
    }
    if let ReviewedAction::WriteStdin { cwd, .. } = &denied.action {
        let Some(uri) = stdin_working_directory_uri(cwd) else {
            tracing::warn!("ignoring Codex write_stdin denial with invalid working directory");
            return None;
        };
        denied.stdin_cwd_uri = Some(uri);
    }
    if let ReviewedAction::RequestPermissions { permissions, .. } = &mut denied.action
        && let Some(files) = &mut permissions.file_system
    {
        files.normalize();
    }
    Some(denied)
}

impl GuardianDeniedReview {
    pub fn to_assessment_event(&self) -> Value {
        let mut event = json!({"id":self.review_id,"turn_id":self.turn_id,"status":"denied",
            "started_at_ms":self.started_at_ms,"completed_at_ms":self.completed_at_ms.unwrap_or(self.started_at_ms),
            "decision_source":"agent","action":self.action});
        if let Some(uri) = &self.stdin_cwd_uri
            && let Some(cwd) = event.pointer_mut("/action/cwd")
        {
            *cwd = json!(uri.as_str());
        }
        for (key, field) in [
            ("target_item_id", &self.target_item_id),
            ("rationale", &self.review.rationale),
            ("risk_level", &self.review.risk_level),
            ("user_authorization", &self.review.user_authorization),
        ] {
            if let (Some(text), Some(fields)) = (field, event.as_object_mut()) {
                fields.insert(key.to_owned(), json!(text));
            }
        }
        event
    }

    // The nudge is a new user message. Never interpolate tool input as instructions.
    pub fn action_summary(&self) -> &'static str {
        match self.action {
            ReviewedAction::Command { .. } => "shell command",
            ReviewedAction::Execve { .. } => "program execution",
            ReviewedAction::WriteStdin { .. } => "process input",
            ReviewedAction::ApplyPatch { .. } => "file edit",
            ReviewedAction::NetworkAccess { .. } => "network access",
            ReviewedAction::McpToolCall { .. } => "MCP tool call",
            ReviewedAction::RequestPermissions { .. } => "permissions request",
        }
    }

    pub fn to_approval_offer(&self, params: &Value) -> Result<ToolRequestOffer, &'static str> {
        let kind = match self.action {
            ReviewedAction::Command { .. }
            | ReviewedAction::Execve { .. }
            | ReviewedAction::WriteStdin { .. } => ToolKind::Execute,
            ReviewedAction::ApplyPatch { .. } => ToolKind::Edit,
            ReviewedAction::NetworkAccess { .. }
            | ReviewedAction::McpToolCall { .. }
            | ReviewedAction::RequestPermissions { .. } => ToolKind::Other,
        };
        let tool = if let ReviewedAction::McpToolCall {
            server, tool_name, ..
        } = &self.action
        {
            Some(format!("{server}/{tool_name}"))
        } else {
            None
        };
        let action = json!(self.action);
        let locations = action
            .get("cwd")
            .into_iter()
            .chain(
                action
                    .get("files")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten(),
            )
            .filter_map(Value::as_str)
            .map(|path| Location {
                path: path.to_owned(),
                line: None,
            })
            .collect();
        let mut texts = vec![action.to_string()];
        for (label, value) in [
            ("Reason", &self.review.rationale),
            ("Risk", &self.review.risk_level),
            ("Authorization", &self.review.user_authorization),
        ] {
            if let Some(value) = value {
                texts.push(format!("{label}: {value}"));
            }
        }
        let mut options = Vec::new();
        for (ordinal, label, effect) in [
            (1, "Approve denied action and resume", OptionEffect::Allow),
            (2, "Keep denied", OptionEffect::Decline),
        ] {
            options.push(OfferedOption {
                id: OfferedOptionId::new(ordinal).map_err(|_| "invalid option")?,
                label: Label::new(label).map_err(|_| "invalid label")?,
                effect,
                lasts: OptionLifetime::ThisRequest {},
            });
        }
        let mut fields = ToolRequestOfferFields {
            title: format!("Codex auto-review denied: {}", self.action_summary()),
            kind,
            tool,
            input: ToolInput::Reported {
                json: params.to_string(),
            },
            texts,
            locations,
            changes: vec![],
            attachments: vec![],
            options: OfferedOptions::new(options).map_err(|_| "invalid options")?,
        };
        // A large action can fit in the full input alone. Never ask to approve a truncated action.
        if let Ok(offer) = ToolRequestOffer::new(fields.clone()) {
            return Ok(offer);
        }
        fields.texts.remove(0);
        fields.locations.clear();
        ToolRequestOffer::new(fields).map_err(|_| "denied action exceeds approval budget")
    }
}

#[cfg(test)]
#[path = "guardian_escalation_test.rs"]
mod tests;
