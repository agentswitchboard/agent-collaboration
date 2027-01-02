//! Native item ids are stable across updates, replay and reconnect.
use serde_json::{Value, json};
use session_event_model::{
    DraftItemBody, ItemCorrelation, ItemFamily, SourceItemKey, TypedItemFact,
    item_size_bounds::{
        COMMAND_CAP, KeptOutput, MESSAGE_TEXT_HEAD, MESSAGE_TEXT_TAIL, PATH_CAP,
        ReportedFileChange, SHORT_FIELD_CAP, TITLE_CAP, bounded_file_changes, bounded_head,
        bounded_head_and_tail, bounded_raw_input,
    },
};
use std::collections::HashMap;
use switchboard_session_payloads::{
    AssistantBody, FileChangeKind, FileDiff, PlanEntry, PlanEntryState, SearchOver, SessionBody,
    ToolAction, ToolCall, ToolKind, ToolState, UsageAmount, UsageMetric, UsageReading, UsageScope,
    UserBody,
};

fn files(item: &Value) -> ToolAction {
    let mut kept = bounded_file_changes(
        item["changes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| {
                let path = row["path"].as_str()?;
                let change = match row.pointer("/kind/type").unwrap_or(&Value::Null).as_str() {
                    Some("add") => FileChangeKind::Added,
                    Some("delete") => FileChangeKind::Removed,
                    _ if row
                        .pointer("/kind/move_path")
                        .unwrap_or(&Value::Null)
                        .is_string() =>
                    {
                        FileChangeKind::Moved { from: path.into() }
                    }
                    _ => FileChangeKind::Changed,
                };
                Some(ReportedFileChange {
                    path: row
                        .pointer("/kind/move_path")
                        .unwrap_or(&Value::Null)
                        .as_str()
                        .unwrap_or(path)
                        .into(),
                    change,
                    old: None,
                    new: row["diff"].as_str().unwrap_or_default(),
                })
            }),
    );
    for change in &mut kept.changes {
        if let Some(FileDiff::Texts { new, .. }) = &mut change.diff {
            change.diff = Some(FileDiff::UnifiedPatch {
                patch: std::mem::take(new),
            });
        }
    }
    ToolAction::FileChange {
        changes: kept.changes,
        omitted_changes: (kept.omitted > 0).then(|| kept.omitted.into()),
    }
}
fn tool(kind: &str, item: &Value, done: bool) -> AssistantBody {
    let (category, action) = match kind {
        "commandExecution" => (
            ToolKind::Execute,
            ToolAction::Shell {
                command: bounded_head(item["command"].as_str().unwrap_or_default(), COMMAND_CAP),
                folder: item["cwd"].as_str().map(|s| bounded_head(s, PATH_CAP)),
            },
        ),
        "fileChange" => (ToolKind::Edit, files(item)),
        "webSearch" => (
            ToolKind::Search,
            ToolAction::Search {
                query: item["query"].as_str().unwrap_or_default().to_owned(),
                over: SearchOver::Web,
            },
        ),
        "imageView" => (
            ToolKind::Read,
            ToolAction::FileRead {
                path: item["path"].as_str().unwrap_or_default().into(),
                lines: None,
            },
        ),
        "collabAgentToolCall" | "subAgentActivity" => (
            ToolKind::Other,
            ToolAction::SubAgent {
                description: item["prompt"].as_str().map(str::to_owned),
                child: None,
            },
        ),
        _ => (
            ToolKind::Other,
            ToolAction::Other {
                input: bounded_raw_input(item.get("arguments").or_else(|| item.get("action"))),
            },
        ),
    };
    let kept = [
        "aggregatedOutput",
        "result",
        "output",
        "contentItems",
        "results",
    ]
    .iter()
    .find_map(|key| item.get(*key).filter(|v| !v.is_null()))
    .map(|v| match v {
        Value::String(text) => KeptOutput::keep(text),
        _ => KeptOutput::keep(&v.to_string()),
    });
    let exit_code = item["exitCode"]
        .as_i64()
        .and_then(|n| i32::try_from(n).ok());
    let message = item
        .pointer("/error/message")
        .unwrap_or(&Value::Null)
        .as_str()
        .map(|s| bounded_head(s, TITLE_CAP));
    let state = if !done || item["status"] == "inProgress" {
        ToolState::Running {
            output_so_far: kept.as_ref().map(KeptOutput::running),
        }
    } else if item["status"] == "declined" {
        ToolState::Declined { message }
    } else if item["status"] == "failed"
        || item["success"] == false
        || exit_code.is_some_and(|code| code != 0)
    {
        ToolState::Failed {
            output: kept.as_ref().map(KeptOutput::finished),
            exit_code,
            message,
        }
    } else {
        ToolState::Completed {
            output: kept.as_ref().map(KeptOutput::finished),
            exit_code,
        }
    };
    let name = item["tool"]
        .as_str()
        .or(item["name"].as_str())
        .unwrap_or(kind);
    AssistantBody::ToolCall {
        call: Box::new(ToolCall {
            source_name: Some(bounded_head(name, SHORT_FIELD_CAP)),
            title: item["server"].as_str().map(|s| bounded_head(s, TITLE_CAP)),
            kind: category,
            action,
            state,
            locations: vec![],
            omitted_locations: None,
        }),
    }
}

fn plan(item: &Value) -> AssistantBody {
    let entries = if let Some(rows) = item["plan"].as_array() {
        rows.iter()
            .map(|row| PlanEntry {
                text: row["step"].as_str().unwrap_or_default().into(),
                state: match row["status"].as_str() {
                    Some("completed") => PlanEntryState::Completed,
                    Some("inProgress") => PlanEntryState::InProgress,
                    _ => PlanEntryState::Pending,
                },
                priority: None,
            })
            .collect()
    } else {
        vec![PlanEntry {
            text: item["text"].as_str().unwrap_or_default().into(),
            state: PlanEntryState::Pending,
            priority: None,
        }]
    };
    AssistantBody::Plan { entries }
}
fn facts(key: &str, family: ItemFamily, body: DraftItemBody, done: bool) -> Vec<TypedItemFact> {
    let correlation = ItemCorrelation {
        family,
        source_key: SourceItemKey::AgentNamed(key.to_owned()),
    };
    let mut facts = vec![TypedItemFact::Drafted {
        correlation: correlation.clone(),
        body,
    }];
    if done {
        facts.push(TypedItemFact::Completed { correlation })
    }
    facts
}
pub(crate) fn session_notice(key: &str, text: String) -> Vec<TypedItemFact> {
    facts(
        key,
        ItemFamily::SessionNote,
        DraftItemBody::Session(SessionBody::Notice { text }),
        true,
    )
}
pub(crate) fn read_only_notice() -> Vec<TypedItemFact> {
    session_notice(
        "codex-external-writer",
        "This Codex chat is currently open in another terminal; history is read-only until that terminal exits.".into(),
    )
}
pub(crate) fn truncated_turn_notice(turn: &str) -> Vec<TypedItemFact> {
    session_notice(
        &format!("{turn}/history-gap"),
        "Older parts of this turn are not shown.".into(),
    )
}

fn user_message_text(item: &Value) -> String {
    let parts = item["content"].as_array().into_iter().flatten();
    let text = parts
        .clone()
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if !text.trim().is_empty() {
        return text;
    }
    match parts
        .filter(|part| matches!(part["type"].as_str(), Some("image" | "localImage")))
        .count()
    {
        0 => text,
        1 => "[Image]".into(),
        count => format!("[{count} images]"),
    }
}

pub(crate) fn project(item: &Value, done: bool) -> Vec<TypedItemFact> {
    let Some(id) = item["id"].as_str().filter(|id| !id.is_empty()) else {
        return vec![];
    };
    let bounded = |s: &str| bounded_head_and_tail(s, MESSAGE_TEXT_HEAD, MESSAGE_TEXT_TAIL);
    let kind = item["type"].as_str().unwrap_or("unknown");
    let notice = match kind {
        "enteredReviewMode" => Some("Entered review mode"),
        "exitedReviewMode" => Some("Exited review mode"),
        "contextCompaction" => Some("Compacted conversation context"),
        "hookPrompt" => Some("Applied hook prompt"),
        _ => None,
    };
    if let Some(text) = notice {
        return facts(
            id,
            ItemFamily::SessionNote,
            DraftItemBody::Session(SessionBody::Notice { text: text.into() }),
            done,
        );
    }
    let (family, body) = match kind {
        "userMessage" => {
            let text = user_message_text(item);
            return facts(
                id,
                ItemFamily::UserMessage,
                DraftItemBody::User(UserBody::Message {
                    text: bounded(&text),
                    sender: String::new(),
                    display_alias: None,
                    body_ref: None,
                }),
                done,
            );
        }
        "agentMessage" => (
            ItemFamily::AgentMessage,
            AssistantBody::Message {
                text: bounded(item["text"].as_str().unwrap_or_default()),
            },
        ),
        "reasoning" => {
            let text = ["summary", "content"]
                .into_iter()
                .flat_map(|key| item[key].as_array().into_iter().flatten())
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n");
            (
                ItemFamily::AgentThought,
                AssistantBody::Thinking {
                    text: bounded(&text),
                },
            )
        }
        "plan" => (ItemFamily::Plan, plan(item)),
        "commandExecution"
        | "fileChange"
        | "mcpToolCall"
        | "dynamicToolCall"
        | "webSearch"
        | "imageView"
        | "imageGeneration"
        | "collabAgentToolCall"
        | "subAgentActivity"
        | "functionCallOutput"
        | "sleep" => (ItemFamily::ToolCall, tool(kind, item, done)),
        _ => (
            ItemFamily::AgentMessage,
            AssistantBody::Other {
                source_kind: kind.to_owned(),
                text: Some(format!("Unknown Codex item ({kind})")),
            },
        ),
    };
    facts(id, family, DraftItemBody::Assistant(body), done)
}

// Only the active turn needs mutable item state. A stable final id suppresses
// duplicate snapshot/live completions until that turn is sealed.
const MAX_ITEMS: usize = 4096;
const MAX_OPEN: usize = 64;
const MAX_OPEN_BYTES: usize = 8 * 1024 * 1024;
struct RunningItem {
    initial: Value,
    bytes: usize,
    text: super::streaming_text::StreamingText,
}
#[derive(Default)]
pub(crate) struct ItemStream {
    completed: std::collections::HashSet<String>,
    open: HashMap<String, RunningItem>,
    open_bytes: usize,
    usage: Option<(String, u64, Option<u64>)>,
}
impl ItemStream {
    pub fn file_changes(&self, id: &str) -> Option<&Value> {
        self.open.get(id)?.initial.get("changes")
    }
    pub fn finish_turn(&mut self, turn: &str) -> Vec<TypedItemFact> {
        self.open.clear();
        self.completed.clear();
        self.open_bytes = 0;
        let Some((id, value, capacity)) = self.usage.take().filter(|(id, _, _)| id == turn) else {
            return vec![];
        };
        let reading = UsageReading {
            metric: UsageMetric::ContextUsed,
            scope: UsageScope::Turn,
            amount: UsageAmount::Count {
                value: value.into(),
                capacity: capacity.map(Into::into),
            },
        };
        facts(
            &format!("{id}/usage"),
            ItemFamily::SessionNote,
            DraftItemBody::Session(SessionBody::Usage { reading }),
            true,
        )
    }
    pub fn update(&mut self, item: &Value, done: bool) -> Vec<TypedItemFact> {
        let Some(id) = item["id"].as_str().filter(|id| !id.is_empty()) else {
            return vec![];
        };
        if self.completed.contains(id) {
            return vec![];
        }
        // Do not keep a second copy of an unbounded native text alongside the accumulator.
        let mut metadata = if done { Value::Null } else { item.clone() };
        let mut text = super::streaming_text::StreamingText::default();
        if let Some(fields) = metadata.as_object_mut() {
            for field in ["text", "aggregatedOutput", "summary", "content"] {
                if let Some(value) = fields.remove(field) {
                    if let Some(piece) = value.as_str() {
                        text.append(piece, field == "aggregatedOutput");
                    }
                    for piece in value
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                    {
                        text.append(piece, false)
                    }
                }
            }
        }
        if !done
            && self
                .open
                .get(id)
                .is_some_and(|old| old.initial == metadata && old.text == text)
        {
            return vec![];
        }
        if let Some(old) = self.open.remove(id) {
            self.open_bytes -= old.bytes
        }
        if done {
            if self.completed.len() < MAX_ITEMS && id.len() <= 1024 {
                self.completed.insert(id.into());
            }
        } else {
            let bytes = metadata.to_string().len();
            if self.open.len() < MAX_OPEN && self.open_bytes.saturating_add(bytes) <= MAX_OPEN_BYTES
            {
                self.open_bytes += bytes;
                self.open.insert(
                    id.into(),
                    RunningItem {
                        initial: metadata,
                        bytes,
                        text,
                    },
                );
            }
        }
        project(item, done)
    }
    pub fn observe(&mut self, method: &str, params: &Value) -> Vec<TypedItemFact> {
        match method {
            "item/started" | "item/completed" => {
                self.update(&params["item"], method == "item/completed")
            }
            "thread/tokenUsage/updated" => {
                if let (Some(turn), Some(used)) = (
                    params["turnId"].as_str(),
                    params
                        .pointer("/tokenUsage/last/totalTokens")
                        .and_then(Value::as_u64),
                ) {
                    self.usage = Some((
                        turn.into(),
                        used,
                        params
                            .pointer("/tokenUsage/modelContextWindow")
                            .and_then(Value::as_u64),
                    ));
                }
                vec![]
            }
            "turn/plan/updated" => self.update(
                &json!({"type":"plan","id":params["turnId"],"plan":params["plan"]}),
                false,
            ),
            "item/commandExecution/outputDelta"
            | "item/fileChange/outputDelta"
            | "item/agentMessage/delta"
            | "item/plan/delta"
            | "item/reasoning/summaryTextDelta"
            | "item/reasoning/textDelta" => self.delta(method, params),
            _ => vec![],
        }
    }
    fn delta(&mut self, method: &str, params: &Value) -> Vec<TypedItemFact> {
        let (Some(id), Some(piece)) = (params["itemId"].as_str(), params["delta"].as_str()) else {
            return vec![];
        };
        let Some(item) = self.open.get_mut(id) else {
            return vec![];
        };
        let output = method.ends_with("/outputDelta");
        item.text.append(piece, output);
        let Some(text) = item.text.snapshot() else {
            return vec![];
        };
        let (family, body) = match method {
            "item/agentMessage/delta" => {
                (ItemFamily::AgentMessage, AssistantBody::Message { text })
            }
            "item/plan/delta" => (
                ItemFamily::Plan,
                AssistantBody::Plan {
                    entries: vec![PlanEntry {
                        text: text.text().to_owned(),
                        state: PlanEntryState::InProgress,
                        priority: None,
                    }],
                },
            ),
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                (ItemFamily::AgentThought, AssistantBody::Thinking { text })
            }
            _ => {
                let kind = item
                    .initial
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let AssistantBody::ToolCall { mut call } = tool(kind, &item.initial, false) else {
                    return vec![];
                };
                call.state = ToolState::Running {
                    output_so_far: Some(text),
                };
                (ItemFamily::ToolCall, AssistantBody::ToolCall { call })
            }
        };
        facts(id, family, DraftItemBody::Assistant(body), false)
    }
}
#[cfg(test)]
#[path = "item_projection_test.rs"]
mod tests;
