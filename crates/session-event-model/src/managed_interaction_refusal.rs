//! Immediate refusal responses for Router-managed provider interactions.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ManagedInteractionRefusal {
    ApprovalsUnavailableOnBuild,
}

impl ManagedInteractionRefusal {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::ApprovalsUnavailableOnBuild => "approvalsUnavailableOnBuild",
        }
    }

    #[must_use]
    pub const fn reason(self) -> &'static str {
        match self {
            Self::ApprovalsUnavailableOnBuild => "approvals are not available on this build",
        }
    }

    /// The Codex 0.166.0 ServerRequest catalogue, including experimental requests.
    #[must_use]
    pub fn codex_response(self, method: &str) -> Option<Value> {
        match method {
            "item/commandExecution/requestApproval" => Some(self.codex_command()),
            "item/fileChange/requestApproval" => Some(self.codex_file_change()),
            "item/permissions/requestApproval" => Some(self.codex_permissions()),
            "item/tool/requestUserInput" => Some(self.codex_user_input()),
            "mcpServer/elicitation/request" => Some(self.codex_mcp_elicitation()),
            // The managed v2 app-server emits the item-scoped approvals above.
            "applyPatchApproval" | "execCommandApproval" => None,
            // These requests require capabilities outside managed prompting.
            "item/tool/call"
            | "account/chatgptAuthTokens/refresh"
            | "attestation/generate"
            | "currentTime/read" => None,
            _ => None, // Unrecognized method, rejected by the pinned schema.
        }
    }

    /// Requests owned by the managed ACP refusal path. The connection guard
    /// claims these before any handler can answer or attach them to a prompt.
    #[must_use]
    pub fn owns_acp_callback(method: &str) -> bool {
        match method {
            "session/request_permission"
            | "cursor/ask_question"
            | "elicitation/create"
            | "cursor/create_plan" => true,
            // Cursor activities have a separate acknowledgement handler.
            "cursor/update_todos" => false,
            // The managed client advertises none of these capabilities.
            "fs/read_text_file"
            | "fs/write_text_file"
            | "terminal/create"
            | "terminal/output"
            | "terminal/release"
            | "terminal/wait_for_exit"
            | "terminal/kill"
            | "mcp/connect"
            | "mcp/message"
            | "mcp/disconnect" => false,
            _ => false, // Other extensions reach method-not-found.
        }
    }

    #[must_use]
    pub fn codex_command(self) -> Value {
        json!({"decision":"cancel"})
    }

    #[must_use]
    pub fn codex_file_change(self) -> Value {
        json!({"decision":"cancel"})
    }

    #[must_use]
    pub fn codex_permissions(self) -> Value {
        json!({"permissions":{},"scope":"turn"})
    }

    #[must_use]
    pub fn codex_user_input(self) -> Value {
        json!({"answers":{}})
    }

    #[must_use]
    pub fn codex_mcp_elicitation(self) -> Value {
        json!({"action":"cancel"})
    }

    #[must_use]
    pub fn acp_permission(self) -> Value {
        json!({"outcome":{"outcome":"cancelled"}})
    }

    #[must_use]
    pub fn acp_question(self) -> Value {
        json!({"outcome":{"outcome":"cancelled"}})
    }

    #[must_use]
    pub fn acp_form(self) -> Value {
        json!({"action":"cancel"})
    }

    #[must_use]
    pub fn acp_cursor_plan(self) -> Value {
        json!({"outcome":"cancelled"})
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExternalProviderApprovalRefusalReason {
    MissingPromptContext,
    ApprovalBrokerUnavailable,
    /// The Router answered the request refused itself. `permission_denial`
    /// says why its in-folder allowance did not allow it first, when the
    /// request reached that rule.
    Managed {
        refusal: ManagedInteractionRefusal,
        permission_denial: Option<PermissionDenialDetail>,
    },
}

impl ExternalProviderApprovalRefusalReason {
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::MissingPromptContext => "missingPromptContext",
            Self::ApprovalBrokerUnavailable => "approvalBrokerUnavailable",
            Self::Managed { refusal, .. } => refusal.code(),
        }
    }

    #[must_use]
    pub const fn message(&self) -> &'static str {
        match self {
            Self::Managed { refusal, .. } => refusal.reason(),
            reason => reason.code(),
        }
    }

    /// Why the in-folder allowance did not allow the refused request.
    #[must_use]
    pub const fn permission_denial(&self) -> Option<&PermissionDenialDetail> {
        match self {
            Self::Managed {
                permission_denial, ..
            } => permission_denial.as_ref(),
            Self::MissingPromptContext | Self::ApprovalBrokerUnavailable => None,
        }
    }
}

/// Why the Router's in-folder allowance did not allow a provider permission
/// request on its own, so the request went on to the refusal or approval path.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionDenialReason {
    /// A named path lies outside the working folder, the scratch folder and
    /// every work root.
    PathOutsideWorkRoots,
    /// The request's tool kind is not one the allowance reads paths from.
    UnsupportedToolKind,
    /// The request names no path, or one the allowance cannot read for
    /// certain: relative, through `..`, a dangling link, a target of the
    /// wrong kind, or a shell command outside the closed set of utilities.
    UnreadableCommandOrTarget,
    /// The offer has no allow-once option, or more than one.
    AmbiguousOrMissingAllowOnceOption,
    /// No in-folder grant applies: the session is not in the Router's auto
    /// mode, its folders could not be resolved, or the request is not the
    /// running turn's.
    NoInFolderGrant,
}

impl PermissionDenialReason {
    /// The reason as it appears on the wire.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::PathOutsideWorkRoots => "pathOutsideWorkRoots",
            Self::UnsupportedToolKind => "unsupportedToolKind",
            Self::UnreadableCommandOrTarget => "unreadableCommandOrTarget",
            Self::AmbiguousOrMissingAllowOnceOption => "ambiguousOrMissingAllowOnceOption",
            Self::NoInFolderGrant => "noInFolderGrant",
        }
    }
}

/// What a refused permission request named and the folders it was checked
/// against, bounded so it fits a log line and a failure message: a title of
/// at most [`PermissionDenialDetail::MAX_TITLE_CHARS`] characters on one
/// line, at most [`PermissionDenialDetail::MAX_PATHS`] paths and
/// [`PermissionDenialDetail::MAX_WORK_ROOTS`] roots, each at most
/// [`PermissionDenialDetail::MAX_PATH_CHARS`] characters.
///
/// Read from JSON, a detail outside those bounds is refused, never cut.
#[derive(Clone, Debug, Eq, PartialEq, JsonSchema, Serialize, Deserialize)]
#[serde(
    rename_all = "camelCase",
    deny_unknown_fields,
    try_from = "PermissionDenialDetailFields"
)]
pub struct PermissionDenialDetail {
    reason: PermissionDenialReason,
    /// The ACP tool kind as the agent sent it (`read`, `search`, `execute`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tool_kind: Option<String>,
    /// The tool call's title.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    /// The paths the request named; for `pathOutsideWorkRoots`, the ones
    /// outside every root.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    paths: Vec<String>,
    /// The canonical working folder, scratch folder and work roots the
    /// request was checked against, when an in-folder grant exists.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    effective_work_roots: Vec<String>,
}

impl PermissionDenialDetail {
    pub const MAX_TITLE_CHARS: usize = 200;
    pub const MAX_PATHS: usize = 8;
    pub const MAX_WORK_ROOTS: usize = 16;
    pub const MAX_PATH_CHARS: usize = 256;

    /// A detail with every field bounded and made single-line.
    #[must_use]
    pub fn new(
        reason: PermissionDenialReason,
        tool_kind: Option<String>,
        title: Option<&str>,
        paths: Vec<String>,
        effective_work_roots: Vec<String>,
    ) -> Self {
        Self {
            reason,
            tool_kind: tool_kind
                .map(|kind| single_line(&kind, Self::MAX_TITLE_CHARS))
                .filter(|kind| !kind.is_empty()),
            title: title
                .map(|title| single_line(title, Self::MAX_TITLE_CHARS))
                .filter(|title| !title.is_empty()),
            paths: bounded_list(paths, Self::MAX_PATHS),
            effective_work_roots: bounded_list(effective_work_roots, Self::MAX_WORK_ROOTS),
        }
    }

    /// The same request checked under `reason` instead.
    #[must_use]
    pub fn with_reason(mut self, reason: PermissionDenialReason) -> Self {
        self.reason = reason;
        self
    }

    /// The same request, naming the folders it was checked against.
    #[must_use]
    pub fn with_effective_work_roots(mut self, roots: Vec<String>) -> Self {
        self.effective_work_roots = bounded_list(roots, Self::MAX_WORK_ROOTS);
        self
    }

    #[must_use]
    pub const fn reason(&self) -> PermissionDenialReason {
        self.reason
    }

    #[must_use]
    pub fn tool_kind(&self) -> Option<&str> {
        self.tool_kind.as_deref()
    }

    #[must_use]
    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    #[must_use]
    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    #[must_use]
    pub fn effective_work_roots(&self) -> &[String] {
        &self.effective_work_roots
    }
}

/// `permission rejected (pathOutsideWorkRoots) for read (Read /etc/hosts):
/// paths=[/etc/hosts]; effectiveWorkRoots=[/project, /scratch]`.
impl std::fmt::Display for PermissionDenialDetail {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "permission rejected ({})", self.reason.code())?;
        if let Some(kind) = &self.tool_kind {
            write!(formatter, " for {kind}")?;
        }
        if let Some(title) = &self.title {
            write!(formatter, " ({title})")?;
        }
        write!(
            formatter,
            ": paths=[{}]; effectiveWorkRoots=[{}]",
            self.paths.join(", "),
            self.effective_work_roots.join(", ")
        )
    }
}

/// A [`PermissionDenialDetail`] as it arrives in JSON, before its bounds are
/// checked.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
#[schemars(rename = "PermissionDenialDetail")]
struct PermissionDenialDetailFields {
    reason: PermissionDenialReason,
    #[serde(default)]
    #[schemars(length(min = 1, max = 200))]
    tool_kind: Option<String>,
    #[serde(default)]
    #[schemars(length(min = 1, max = 200))]
    title: Option<String>,
    #[serde(default)]
    #[schemars(length(max = 8))]
    paths: Vec<String>,
    #[serde(default)]
    #[schemars(length(max = 16))]
    effective_work_roots: Vec<String>,
}

impl TryFrom<PermissionDenialDetailFields> for PermissionDenialDetail {
    type Error = String;

    fn try_from(fields: PermissionDenialDetailFields) -> Result<Self, Self::Error> {
        if let Some(kind) = &fields.tool_kind {
            check_one_line("toolKind", kind, Self::MAX_TITLE_CHARS)?;
        }
        if let Some(title) = &fields.title {
            check_one_line("title", title, Self::MAX_TITLE_CHARS)?;
        }
        check_bounded_list("paths", &fields.paths, Self::MAX_PATHS)?;
        check_bounded_list(
            "effectiveWorkRoots",
            &fields.effective_work_roots,
            Self::MAX_WORK_ROOTS,
        )?;
        Ok(Self {
            reason: fields.reason,
            tool_kind: fields.tool_kind,
            title: fields.title,
            paths: fields.paths,
            effective_work_roots: fields.effective_work_roots,
        })
    }
}

/// Refuses `text` unless it is what the constructor would keep: 1 to
/// `max_chars` characters on one line, with no control character, line or
/// paragraph separator, or surrounding space.
fn check_one_line(field: &str, text: &str, max_chars: usize) -> Result<(), String> {
    if text.is_empty() || single_line(text, max_chars) != text {
        return Err(format!(
            "permissionDenial {field} must be 1 to {max_chars} characters on one line, with no control character, line or paragraph separator, or surrounding space"
        ));
    }
    Ok(())
}

fn check_bounded_list(field: &str, entries: &[String], max_entries: usize) -> Result<(), String> {
    if entries.len() > max_entries {
        return Err(format!(
            "permissionDenial {field} holds {} entries; at most {max_entries} are allowed",
            entries.len()
        ));
    }
    entries
        .iter()
        .try_for_each(|entry| check_one_line(field, entry, PermissionDenialDetail::MAX_PATH_CHARS))
}

fn bounded_list(entries: Vec<String>, max_entries: usize) -> Vec<String> {
    entries
        .iter()
        .map(|entry| single_line(entry, PermissionDenialDetail::MAX_PATH_CHARS))
        .filter(|entry| !entry.is_empty())
        .take(max_entries)
        .collect()
}

/// `text` on one line, control characters and the Unicode line and paragraph
/// separators as spaces, cut to `max_chars`.
fn single_line(text: &str, max_chars: usize) -> String {
    text.chars()
        .map(|character| {
            if character.is_control() || matches!(character, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                character
            }
        })
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_owned()
}

#[cfg(test)]
#[path = "managed_interaction_refusal_test.rs"]
mod tests;
