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
pub(crate) fn project(item: &Value, done: bool) -> Vec<TypedItemFact> {
    let Some(id) = item["id"].as_str().filter(|id| !id.is_empty()) else {
        return vec![];
    };
    let bounded = |s: &str| bounded_head_and_tail(s, MESSAGE_TEXT_HEAD, MESSAGE_TEXT_TAIL);
    let kind = item["type"].as_str().unwrap_or("unknown");
    let (family, body) = match kind {
        "userMessage" => {
            let text = item["content"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|part| part["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n");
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
        "enteredReviewMode" | "exitedReviewMode" | "contextCompaction" | "hookPrompt" => {
            return facts(
                id,
                ItemFamily::SessionNote,
                DraftItemBody::Session(SessionBody::Notice { text: kind.into() }),
                done,
            );
        }
        _ => (
            ItemFamily::SessionNote,
            AssistantBody::Other {
                source_kind: kind.to_owned(),
                text: Some(format!("Unknown Codex item ({kind})")),
            },
        ),
    };
    facts(id, family, DraftItemBody::Assistant(body), done)
}
fn usage(params: &Value) -> Vec<TypedItemFact> {
    let Some(turn) = params["turnId"].as_str() else {
        return vec![];
    };
    let total = params.pointer("/tokenUsage/total").unwrap_or(&Value::Null);
    [
        ("inputTokens", UsageMetric::InputTokens),
        ("outputTokens", UsageMetric::OutputTokens),
        ("reasoningOutputTokens", UsageMetric::ReasoningTokens),
        ("cachedInputTokens", UsageMetric::CacheReadTokens),
        ("cacheWriteInputTokens", UsageMetric::CacheWriteTokens),
    ]
    .into_iter()
    .flat_map(|(key, metric)| {
        let Some(value) = total[key].as_u64() else {
            return vec![];
        };
        facts(
            &format!("{turn}/{key}"),
            ItemFamily::SessionNote,
            DraftItemBody::Session(SessionBody::Usage {
                reading: UsageReading {
                    metric,
                    scope: UsageScope::Session,
                    amount: UsageAmount::Count {
                        value: value.into(),
                        capacity: None,
                    },
                },
            }),
            false,
        )
    })
    .collect()
}
#[derive(Default)]
pub(crate) struct ItemStream {
    completed: std::collections::HashSet<String>,
    open: HashMap<String, Value>,
}
impl ItemStream {
    pub fn file_changes(&self, id: &str) -> Option<&Value> {
        self.open.get(id)?.get("changes")
    }
    pub fn update(&mut self, item: &Value, done: bool) -> Vec<TypedItemFact> {
        let Some(id) = item["id"].as_str() else {
            return vec![];
        };
        if self.completed.contains(id) {
            return vec![];
        }
        if done {
            self.completed.insert(id.into());
            self.open.remove(id);
        } else if self.open.insert(id.into(), item.clone()).as_ref() == Some(item) {
            return vec![];
        }
        project(item, done)
    }
    pub fn observe(&mut self, method: &str, params: &Value) -> Vec<TypedItemFact> {
        match method {
            "item/started" | "item/completed" => {
                self.update(&params["item"], method == "item/completed")
            }
            "thread/tokenUsage/updated" => usage(params),
            "turn/plan/updated" => self.update(
                &json!({"type":"plan","id":params["turnId"],"plan":params["plan"]}),
                false,
            ),
            "item/commandExecution/outputDelta" | "item/agentMessage/delta" => {
                let Some(entry) = params["itemId"]
                    .as_str()
                    .and_then(|id| self.open.get_mut(id))
                else {
                    return vec![];
                };
                let key = if method == "item/agentMessage/delta" {
                    "text"
                } else {
                    "aggregatedOutput"
                };
                let mut text = entry[key].take().as_str().unwrap_or_default().to_owned();
                text.push_str(params["delta"].as_str().unwrap_or_default());
                entry[key] = Value::String(text);
                project(entry, false)
            }
            _ => vec![],
        }
    }
}

#[cfg(test)]
#[path = "items_test.rs"]
mod tests;
