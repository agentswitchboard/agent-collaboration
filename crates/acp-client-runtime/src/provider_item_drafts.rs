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
#[path = "structured_tool_input.rs"]
mod structured_tool_input;
use session_event_model::{DraftItemBody, ItemFamily};
use structured_tool_input::{StructuredInput, field};
use switchboard_session_payloads::{
    AssistantBody, BoundedText, DecimalCount, FileChangeKind, FileLocation, PlanEntry,
    PlanEntryPriority, PlanEntryState, RawInput, SessionBody, ToolAction, ToolCall, ToolKind,
    ToolState, UserBody,
};

use crate::item_size_bounds::{
    COMMAND_CAP, KeptFileChanges, KeptOutput, METADATA_BUDGET, PATH_CAP, ReportedFileChange,
    SHORT_FIELD_CAP, STAMPED_ENVELOPE_HEADROOM, TITLE_CAP, bounded_file_changes, bounded_head,
    bounded_raw_input, encoded_text_bytes, locations_within,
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

/// Retain bounded structured fields even if the raw input exceeds its separate cap.
#[derive(Clone, Debug)]
struct KeptInput {
    structured: StructuredInput,
    command: Option<BoundedText>,
    folder: Option<BoundedText>,
    raw: RawInput,
}

/// Keep structured failure details separate from printable output.
#[derive(Clone, Debug)]
struct KeptRawOutput {
    text: KeptOutput,
    exit_code: Option<i32>,
    declined: bool,
    failure_message: Option<BoundedText>,
}

/// Everything the agent has reported about one tool call so far, each field kept only as
/// far as any body built from it can show (D22, D47), with the full sizes its cuts report.
/// An update replaces the fields it carries, so however long the run and however large
/// the tool's results, a record never holds more than its caps.
#[derive(Clone, Debug)]
pub(crate) struct AcpToolCallRecord {
    name: Option<BoundedText>,
    kind: AcpKind,
    title: Option<BoundedText>,
    status: AcpStatus,
    /// The latest content's changed files that fit the item's change list and diff
    /// budgets, and how many more it reported.
    changes: KeptFileChanges,
    /// The latest content's text blocks, joined, when it has any.
    content_output: Option<KeptOutput>,
    /// The locations that fit the whole metadata budget, and how many more were reported.
    locations: Vec<FileLocation>,
    omitted_locations: u64,
    input: Option<KeptInput>,
    raw_output: Option<KeptRawOutput>,
    permission_declined: bool,
    declined_message: Option<BoundedText>,
}

impl AcpToolCallRecord {
    pub(crate) fn decline(&mut self, message: Option<String>) {
        self.permission_declined = true;
        self.declined_message = message.map(|s| bounded_head(&s, TITLE_CAP));
    }
    pub(crate) fn is_final(&self) -> bool {
        final_tool_status(self.status)
    }

    // Late reports can correct a result, but cannot reopen the call.
    fn status_after(&self, reported: AcpStatus) -> AcpStatus {
        if self.is_final() && !final_tool_status(reported) {
            self.status
        } else {
            reported
        }
    }

    pub(crate) fn replace_from_call(&mut self, call: &AcpToolCall) {
        let mut replacement = Self::started(call);
        replacement.status = self.status_after(call.status);
        replacement.permission_declined = self.permission_declined;
        replacement.declined_message = self.declined_message.take();
        *self = replacement;
    }

    pub(crate) fn started(call: &AcpToolCall) -> Self {
        let mut record = Self::unannounced();
        record.set_name(call.name.as_deref());
        record.kind = call.kind;
        record.set_title(&call.title);
        record.status = call.status;
        record.set_content(&call.content);
        record.set_locations(&call.locations);
        record.input = call.raw_input.as_ref().map(kept_input);
        record.raw_output = call.raw_output.as_ref().map(kept_raw_output);
        record
    }

    /// An update for a tool call whose start this run did not see.
    pub(crate) fn unannounced() -> Self {
        Self {
            name: None,
            kind: AcpKind::Other,
            title: None,
            status: AcpStatus::Pending,
            changes: KeptFileChanges::default(),
            content_output: None,
            locations: Vec::new(),
            omitted_locations: 0,
            input: None,
            raw_output: None,
            permission_declined: false,
            declined_message: None,
        }
    }

    /// Replace only the fields the update carries; earlier fields stay.
    pub(crate) fn merge(&mut self, fields: &ToolCallUpdateFields) {
        if let Some(name) = &fields.name {
            self.set_name(Some(name));
        }
        if let Some(kind) = fields.kind {
            self.kind = kind;
        }
        if let Some(title) = &fields.title {
            self.set_title(title);
        }
        if let Some(status) = fields.status {
            self.status = self.status_after(status);
        }
        if let Some(content) = &fields.content {
            self.set_content(content);
        }
        if let Some(locations) = &fields.locations {
            self.set_locations(locations);
        }
        if let Some(raw_input) = &fields.raw_input {
            self.input = Some(kept_input(raw_input));
        }
        if let Some(raw_output) = &fields.raw_output {
            self.raw_output = Some(kept_raw_output(raw_output));
        }
    }

    fn set_name(&mut self, name: Option<&str>) {
        self.name = name.map(|name| bounded_head(name, SHORT_FIELD_CAP));
    }

    fn set_title(&mut self, title: &str) {
        self.title = (!title.is_empty()).then(|| bounded_head(title, TITLE_CAP));
    }

    /// A file change when the agent sent diffs, and the output its text blocks carry.
    fn set_content(&mut self, content: &[ToolCallContent]) {
        self.changes = bounded_file_changes(content.iter().filter_map(|content| match content {
            ToolCallContent::Diff(diff) => Some(ReportedFileChange {
                path: diff.path.to_string_lossy(),
                change: if diff.old_text.is_some() {
                    FileChangeKind::Changed
                } else {
                    FileChangeKind::Added
                },
                old: diff.old_text.as_deref(),
                new: &diff.new_text,
            }),
            _ => None,
        }));
        let texts = content
            .iter()
            .filter_map(|content| match content {
                ToolCallContent::Content(content) => match &content.content {
                    ContentBlock::Text(text) => Some(text.text.as_str()),
                    _ => None,
                },
                _ => None,
            })
            .collect::<Vec<_>>();
        self.content_output = (!texts.is_empty()).then(|| KeptOutput::keep(&texts.join("\n")));
    }

    fn set_locations(&mut self, locations: &[ToolCallLocation]) {
        let (kept, omitted) = locations_within(
            locations.iter().map(|location| FileLocation {
                path: bounded_head(&location.path.to_string_lossy(), PATH_CAP),
                line: location.line,
            }),
            METADATA_BUDGET,
        );
        self.locations = kept;
        self.omitted_locations = omitted;
    }

    /// The tool call's item body, cut to its caps.
    pub(crate) fn body(&self, input: ToolInputReport) -> DraftItemBody {
        let action = match input {
            ToolInputReport::Reported => self.action(),
            ToolInputReport::WithheldForDebugControl => ToolAction::NotReported,
        };
        let state = self.state();
        let message = match &state {
            ToolState::Declined { message } | ToolState::Failed { message, .. } => message.as_ref(),
            _ => None,
        };
        let fixed_metadata = message.map_or(0, |m| encoded_text_bytes(m.text()))
            + self
                .title
                .as_ref()
                .map_or(0, |title| encoded_text_bytes(title.text()))
            + self
                .name
                .as_ref()
                .map_or(0, |name| encoded_text_bytes(name.text()))
            + match &action {
                ToolAction::Shell { command, folder } => {
                    encoded_text_bytes(command.text())
                        + folder
                            .as_ref()
                            .map_or(0, |folder| encoded_text_bytes(folder.text()))
                }
                ToolAction::FileRead { .. }
                | ToolAction::Search { .. }
                | ToolAction::Fetch { .. }
                | ToolAction::SubAgent { .. } => {
                    serde_json::to_vec(&action).map_or(METADATA_BUDGET, |bytes| bytes.len())
                }
                _ => 0,
            };
        let (locations, omitted) = locations_within(
            self.locations.iter().cloned(),
            METADATA_BUDGET.saturating_sub(STAMPED_ENVELOPE_HEADROOM + fixed_metadata),
        );
        let omitted = omitted.saturating_add(self.omitted_locations);
        DraftItemBody::Assistant(AssistantBody::ToolCall {
            call: Box::new(ToolCall {
                source_name: self.name.clone(),
                kind: tool_kind(self.kind),
                title: self.title.clone(),
                action,
                state,
                locations,
                omitted_locations: (omitted > 0).then(|| DecimalCount::from(omitted)),
            }),
        })
    }

    fn action(&self) -> ToolAction {
        let KeptFileChanges { changes, omitted } = &self.changes;
        if !changes.is_empty() || *omitted > 0 {
            return ToolAction::FileChange {
                changes: changes.clone(),
                omitted_changes: (*omitted > 0).then(|| DecimalCount::from(*omitted)),
            };
        }
        let absent = StructuredInput::default();
        let structured = self
            .input
            .as_ref()
            .map_or(&absent, |input| &input.structured);
        if let Some(action) = structured.action(
            self.kind,
            self.name.as_ref().map_or("", BoundedText::text),
            &self.locations,
        ) {
            return action;
        }
        match &self.input {
            Some(KeptInput {
                command: Some(command),
                folder,
                ..
            }) if self.kind == AcpKind::Execute => ToolAction::Shell {
                command: command.clone(),
                folder: folder.clone(),
            },
            Some(input) => ToolAction::Other {
                input: input.raw.clone(),
            },
            None => ToolAction::NotReported,
        }
    }

    /// The reported status, with output and exit code only from what the agent sent:
    /// text content blocks, or without any the raw output as the agent sent it.
    fn state(&self) -> ToolState {
        let output = self
            .content_output
            .as_ref()
            .or_else(|| self.raw_output.as_ref().map(|raw| &raw.text));
        let exit_code = self.raw_output.as_ref().and_then(|raw| raw.exit_code);
        let failure_message = self
            .raw_output
            .as_ref()
            .and_then(|raw| raw.failure_message.clone());
        match self.status {
            AcpStatus::InProgress => ToolState::Running {
                output_so_far: output.map(KeptOutput::running),
            },
            AcpStatus::Completed => ToolState::Completed {
                output: output.map(KeptOutput::finished),
                exit_code,
            },
            AcpStatus::Failed
                if self.permission_declined
                    || self.raw_output.as_ref().is_some_and(|raw| raw.declined) =>
            {
                ToolState::Declined {
                    message: self.declined_message.clone().or(failure_message),
                }
            }
            AcpStatus::Failed => ToolState::Failed {
                output: output.map(KeptOutput::finished),
                exit_code,
                message: failure_message,
            },
            _ => ToolState::Pending,
        }
    }

    /// The text bytes this record holds, for checking that it stays within its caps.
    #[cfg(test)]
    pub(crate) fn retained_bytes(&self) -> usize {
        use switchboard_session_payloads::{FileChange, FileDiff};

        let text = |text: &BoundedText| text.text().len();
        let diff_bytes = |change: &FileChange| match &change.diff {
            Some(FileDiff::Texts { old, new }) => old.as_ref().map_or(0, String::len) + new.len(),
            Some(FileDiff::UnifiedPatch { patch }) => patch.len(),
            Some(FileDiff::Cut { .. }) | None => 0,
        };
        self.name.as_ref().map_or(0, text)
            + self.title.as_ref().map_or(0, text)
            + self
                .changes
                .changes
                .iter()
                .map(|change| text(&change.path) + diff_bytes(change))
                .sum::<usize>()
            + self
                .content_output
                .as_ref()
                .map_or(0, KeptOutput::kept_bytes)
            + self
                .locations
                .iter()
                .map(|location| text(&location.path))
                .sum::<usize>()
            + self.input.as_ref().map_or(0, |input| {
                input.structured.retained_bytes()
                    + input.command.as_ref().map_or(0, text)
                    + input.folder.as_ref().map_or(0, text)
                    + match &input.raw {
                        RawInput::Value { value } => value.to_string().len(),
                        RawInput::NotReported | RawInput::TooLarge { .. } => 0,
                    }
            })
            + self.raw_output.as_ref().map_or(0, |raw| {
                raw.text.kept_bytes() + raw.failure_message.as_ref().map_or(0, text)
            })
            + self.declined_message.as_ref().map_or(0, text)
    }
}

const fn final_tool_status(status: AcpStatus) -> bool {
    matches!(status, AcpStatus::Completed | AcpStatus::Failed)
}

fn kept_input(input: &Value) -> KeptInput {
    KeptInput {
        structured: StructuredInput::keep(input),
        command: shell_command(input).map(|command| bounded_head(&command, COMMAND_CAP)),
        folder: input
            .get("cwd")
            .and_then(Value::as_str)
            .map(|folder| bounded_head(folder, PATH_CAP)),
        raw: bounded_raw_input(Some(input)),
    }
}

fn kept_raw_output(output: &Value) -> KeptRawOutput {
    KeptRawOutput {
        declined: ["declined", "denied", "permission_denied"]
            .iter()
            .any(|key| output.get(key).and_then(Value::as_bool) == Some(true))
            || ["status", "code"].iter().any(|key| {
                matches!(
                    output.get(key).and_then(Value::as_str),
                    Some("declined" | "denied" | "rejected" | "cancelled")
                )
            }),
        failure_message: field(output, &["error", "message", "error_message", "reason"])
            .or_else(|| field(output.get("error")?, &["message"]))
            .map(|s| bounded_head(s, TITLE_CAP)),
        text: match output {
            Value::String(text) => KeptOutput::keep(text),
            other => KeptOutput::keep(&other.to_string()),
        },
        exit_code: ["exit_code", "exitCode"]
            .into_iter()
            .find_map(|key| output.get(key).and_then(Value::as_i64))
            .and_then(|code| i32::try_from(code).ok()),
    }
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

/// A user's, the assistant's or a thinking part's item body, from its text already cut to
/// its first 256 KiB and last 64 KiB (D47, `MessageTextSoFar`).
pub(crate) fn text_body(family: ItemFamily, text: BoundedText) -> DraftItemBody {
    match family {
        ItemFamily::UserMessage => DraftItemBody::User(UserBody::Message {
            text,
            sender: String::new(),
            display_alias: None,
            body_ref: None,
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
