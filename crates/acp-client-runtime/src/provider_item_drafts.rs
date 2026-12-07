//! Fill typed item bodies with what an ACP agent reported (session-stream R22, R23, R28).
//!
//! A tool call's messages are merged by tool-call id: each update replaces only the fields
//! it carries. Every body is cut to its caps (D22, D47) before it leaves the harness. The
//! mapping reads only structured fields: a failure or an exit code is never guessed from
//! text, and a field the agent did not report stays "not reported", never empty.

use agent_client_protocol::schema::v1::{
    ContentBlock, Plan, PlanEntryPriority as AcpPriority, PlanEntryStatus as AcpPlanStatus,
    ToolCall as AcpToolCall, ToolCallContent, ToolCallLocation, ToolCallStatus as AcpStatus,
    ToolCallUpdateFields, ToolKind as AcpKind,
};
use serde_json::Value;
use session_event_model::{DraftItemBody, ItemFamily};
use switchboard_session_payloads::{
    AssistantBody, FileChange, FileChangeKind, FileDiff, PlanEntry, PlanEntryPriority,
    PlanEntryState, SessionBody, ToolAction, ToolCall, ToolKind, ToolState, UserBody,
};

use crate::item_size_bounds::{
    COMMAND_CAP, FINISHED_OUTPUT_HEAD, FINISHED_OUTPUT_TAIL, MESSAGE_TEXT_HEAD, MESSAGE_TEXT_TAIL,
    METADATA_BUDGET, RUNNING_OUTPUT_TAIL, STAMPED_ENVELOPE_HEADROOM, TITLE_CAP,
    bounded_file_changes, bounded_head, bounded_head_and_tail, bounded_locations,
    bounded_raw_input, bounded_tail, encoded_text_bytes,
};

/// Whether the tool's requested input reaches the item. Only the debug-build drop control
/// (V14's negative control) withholds it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ToolInputReport {
    Reported,
    WithheldForDebugControl,
}

/// Debug builds only: when set, tool input is withheld before publication, so a live
/// capture can show that its check fails without it (V14's negative control).
pub const DEBUG_DROP_TOOL_INPUT_ENV: &str = "CODEX_ROUTER_DEBUG_DROP_TOOL_INPUT";

impl ToolInputReport {
    pub(crate) fn from_debug_control() -> Self {
        #[cfg(debug_assertions)]
        if std::env::var_os(DEBUG_DROP_TOOL_INPUT_ENV).is_some() {
            return Self::WithheldForDebugControl;
        }
        Self::Reported
    }
}

/// Everything the agent has reported about one tool call so far.
#[derive(Clone, Debug)]
pub(crate) struct AcpToolCallRecord {
    name: Option<String>,
    kind: AcpKind,
    title: String,
    status: AcpStatus,
    content: Vec<ToolCallContent>,
    locations: Vec<ToolCallLocation>,
    raw_input: Option<Value>,
    raw_output: Option<Value>,
}

impl AcpToolCallRecord {
    pub(crate) fn started(call: &AcpToolCall) -> Self {
        Self {
            name: call.name.clone(),
            kind: call.kind,
            title: call.title.clone(),
            status: call.status,
            content: call.content.clone(),
            locations: call.locations.clone(),
            raw_input: call.raw_input.clone(),
            raw_output: call.raw_output.clone(),
        }
    }

    /// An update for a tool call whose start this run did not see.
    pub(crate) fn unannounced() -> Self {
        Self {
            name: None,
            kind: AcpKind::Other,
            title: String::new(),
            status: AcpStatus::Pending,
            content: Vec::new(),
            locations: Vec::new(),
            raw_input: None,
            raw_output: None,
        }
    }

    /// Replace only the fields the update carries; earlier fields stay.
    pub(crate) fn merge(&mut self, fields: &ToolCallUpdateFields) {
        if let Some(name) = &fields.name {
            self.name = Some(name.clone());
        }
        if let Some(kind) = fields.kind {
            self.kind = kind;
        }
        if let Some(title) = &fields.title {
            self.title.clone_from(title);
        }
        if let Some(status) = fields.status {
            self.status = status;
        }
        if let Some(content) = &fields.content {
            self.content.clone_from(content);
        }
        if let Some(locations) = &fields.locations {
            self.locations.clone_from(locations);
        }
        if let Some(raw_input) = &fields.raw_input {
            self.raw_input = Some(raw_input.clone());
        }
        if let Some(raw_output) = &fields.raw_output {
            self.raw_output = Some(raw_output.clone());
        }
    }

    /// The tool call's item body, cut to its caps.
    pub(crate) fn body(&self, input: ToolInputReport) -> DraftItemBody {
        let title = (!self.title.is_empty()).then(|| bounded_head(&self.title, TITLE_CAP));
        let action = match input {
            ToolInputReport::Reported => self.action(),
            ToolInputReport::WithheldForDebugControl => ToolAction::NotReported,
        };
        let fixed_metadata = title
            .as_ref()
            .map_or(0, |title| encoded_text_bytes(title.text()))
            + self.name.as_deref().map_or(0, encoded_text_bytes)
            + match &action {
                ToolAction::Shell { command, folder } => {
                    encoded_text_bytes(command.text())
                        + folder.as_deref().map_or(0, encoded_text_bytes)
                }
                _ => 0,
            };
        let (locations, omitted_locations) = bounded_locations(
            self.locations
                .iter()
                .map(|location| (location.path.to_string_lossy().into_owned(), location.line)),
            METADATA_BUDGET.saturating_sub(STAMPED_ENVELOPE_HEADROOM + fixed_metadata),
        );
        DraftItemBody::Assistant(AssistantBody::ToolCall {
            call: Box::new(ToolCall {
                source_name: self.name.clone(),
                kind: tool_kind(self.kind),
                title,
                action,
                state: self.state(),
                locations,
                omitted_locations,
            }),
        })
    }

    /// A file change when the agent sent diffs; a shell command when an execute tool named
    /// its command; otherwise the raw input as "other", or "not reported" when absent.
    fn action(&self) -> ToolAction {
        let changes = self
            .content
            .iter()
            .filter_map(|content| match content {
                ToolCallContent::Diff(diff) => Some(FileChange {
                    path: diff.path.to_string_lossy().into_owned(),
                    change: if diff.old_text.is_some() {
                        FileChangeKind::Changed
                    } else {
                        FileChangeKind::Added
                    },
                    diff: Some(FileDiff::Texts {
                        old: diff.old_text.clone(),
                        new: diff.new_text.clone(),
                    }),
                }),
                _ => None,
            })
            .collect::<Vec<_>>();
        if !changes.is_empty() {
            return ToolAction::FileChange {
                changes: bounded_file_changes(changes),
            };
        }
        if self.kind == AcpKind::Execute
            && let Some(command) = self.raw_input.as_ref().and_then(shell_command)
        {
            return ToolAction::Shell {
                command: bounded_head(&command, COMMAND_CAP),
                folder: self
                    .raw_input
                    .as_ref()
                    .and_then(|input| input.get("cwd"))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            };
        }
        match &self.raw_input {
            Some(input) => ToolAction::Other {
                input: bounded_raw_input(Some(input)),
            },
            None => ToolAction::NotReported,
        }
    }

    /// The reported status, with output and exit code only from what the agent sent.
    fn state(&self) -> ToolState {
        let output = self.reported_output();
        let exit_code = self.reported_exit_code();
        match self.status {
            AcpStatus::InProgress => ToolState::Running {
                output_so_far: output.map(|output| bounded_tail(&output, RUNNING_OUTPUT_TAIL)),
            },
            AcpStatus::Completed => ToolState::Completed {
                output: output.map(|output| finished_output(&output)),
                exit_code,
            },
            AcpStatus::Failed => ToolState::Failed {
                output: output.map(|output| finished_output(&output)),
                exit_code,
                message: None,
            },
            _ => ToolState::Pending,
        }
    }

    /// Text content blocks, in order; without any, the raw output as the agent sent it.
    fn reported_output(&self) -> Option<String> {
        let texts = self
            .content
            .iter()
            .filter_map(|content| match content {
                ToolCallContent::Content(content) => match &content.content {
                    ContentBlock::Text(text) => Some(text.text.as_str()),
                    _ => None,
                },
                _ => None,
            })
            .collect::<Vec<_>>();
        if !texts.is_empty() {
            return Some(texts.join("\n"));
        }
        match self.raw_output.as_ref()? {
            Value::String(text) => Some(text.clone()),
            other => Some(other.to_string()),
        }
    }

    fn reported_exit_code(&self) -> Option<i32> {
        let output = self.raw_output.as_ref()?;
        ["exit_code", "exitCode"]
            .into_iter()
            .find_map(|key| output.get(key).and_then(Value::as_i64))
            .and_then(|code| i32::try_from(code).ok())
    }
}

fn finished_output(output: &str) -> switchboard_session_payloads::BoundedText {
    bounded_head_and_tail(output, FINISHED_OUTPUT_HEAD, FINISHED_OUTPUT_TAIL)
}

/// The command an execute tool's input names, as a string or as its argument list.
fn shell_command(input: &Value) -> Option<String> {
    match input.get("command")? {
        Value::String(command) => Some(command.clone()),
        Value::Array(arguments) => arguments
            .iter()
            .map(|argument| argument.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .map(|arguments| arguments.join(" ")),
        _ => None,
    }
}

const fn tool_kind(kind: AcpKind) -> ToolKind {
    match kind {
        AcpKind::Read => ToolKind::Read,
        AcpKind::Edit => ToolKind::Edit,
        AcpKind::Delete => ToolKind::Delete,
        AcpKind::Move => ToolKind::Move,
        AcpKind::Search => ToolKind::Search,
        AcpKind::Execute => ToolKind::Execute,
        AcpKind::Think => ToolKind::Think,
        AcpKind::Fetch => ToolKind::Fetch,
        _ => ToolKind::Other,
    }
}

/// A user's, the assistant's or a thinking part's text, cut to its first 256 KiB and
/// last 64 KiB (D47).
pub(crate) fn text_body(family: ItemFamily, text: &str) -> DraftItemBody {
    let text = bounded_head_and_tail(text, MESSAGE_TEXT_HEAD, MESSAGE_TEXT_TAIL);
    match family {
        ItemFamily::UserMessage => DraftItemBody::User(UserBody::Message {
            text,
            sender: String::new(),
        }),
        ItemFamily::AgentThought => DraftItemBody::Assistant(AssistantBody::Thinking { text }),
        _ => DraftItemBody::Assistant(AssistantBody::Message { text }),
    }
}

pub(crate) fn plan_body(plan: &Plan) -> DraftItemBody {
    DraftItemBody::Assistant(AssistantBody::Plan {
        entries: plan
            .entries
            .iter()
            .map(|entry| PlanEntry {
                text: entry.content.clone(),
                state: match entry.status {
                    AcpPlanStatus::InProgress => PlanEntryState::InProgress,
                    AcpPlanStatus::Completed => PlanEntryState::Completed,
                    _ => PlanEntryState::Pending,
                },
                priority: match entry.priority {
                    AcpPriority::High => Some(PlanEntryPriority::High),
                    AcpPriority::Medium => Some(PlanEntryPriority::Medium),
                    AcpPriority::Low => Some(PlanEntryPriority::Low),
                    _ => None,
                },
            })
            .collect(),
    })
}

/// What a session-level update becomes in the item.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SessionNoteKind<'kind> {
    SettingChange,
    Notice,
    Other(&'kind str),
}

pub(crate) fn session_body(kind: SessionNoteKind<'_>, text: String) -> DraftItemBody {
    DraftItemBody::Session(match kind {
        SessionNoteKind::SettingChange => SessionBody::SettingChange { text },
        SessionNoteKind::Notice => SessionBody::Notice { text },
        SessionNoteKind::Other(source_kind) => SessionBody::Other {
            source_kind: source_kind.to_owned(),
            text: Some(text),
        },
    })
}

#[cfg(test)]
#[path = "provider_item_drafts_test.rs"]
mod tests;
