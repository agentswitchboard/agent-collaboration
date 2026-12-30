use crate::protocol::{Notice, Notification};
use serde_json::Value;
use session_event_model::{
    DraftItemBody as Body, ItemCorrelation, ItemFamily as Family, SessionEvent, SessionItem,
    SessionItemKind as Kind, SourceItemKey, ToolCallStatus, TypedItemFact,
};
use std::collections::HashMap;
use switchboard_harness_contracts::SessionObservation;
use switchboard_session_payloads::{
    AssistantBody, BoundedText, FileChange, FileChangeKind, FileDiff, LineRange, RawInput,
    SearchOver, SessionBody, ToolAction, ToolCall, ToolKind, ToolState, UsageAmount, UsageMetric,
    UsageReading, UsageScope, UserBody,
};
pub type Observation = SessionObservation<SessionEvent, TypedItemFact>;
#[derive(Default)]
pub struct Projection {
    tools: HashMap<String, ToolCall>,
    subagents: HashMap<String, String>,
    partials: std::collections::BTreeMap<(String, bool, u64), PartialText>,
    next_partial: u64,
}
struct PartialText {
    id: String,
    first_seen: u64,
    kept: String,
    bytes: u64,
}
impl PartialText {
    fn new(first_seen: u64) -> Self {
        Self {
            id: uuid::Uuid::now_v7().to_string(),
            first_seen,
            kept: String::new(),
            bytes: 0,
        }
    }
    fn append(&mut self, chunk: &str) {
        let remaining = 65536usize.saturating_sub(self.kept.len());
        if self.bytes == self.kept.len() as u64 && remaining > 0 {
            self.kept.push_str(
                chunk
                    .get(..chunk.floor_char_boundary(remaining))
                    .unwrap_or_default(),
            );
        }
        self.bytes = self.bytes.saturating_add(chunk.len() as u64);
    }
    fn text(&self) -> BoundedText {
        if self.bytes == self.kept.len() as u64 {
            return BoundedText::whole(self.kept.clone());
        }
        BoundedText::cut(self.kept.clone(), self.bytes.into())
            .unwrap_or_else(|_| BoundedText::whole(self.kept.clone()))
    }
}
fn bounded(text: &str, cap: usize) -> BoundedText {
    if text.len() <= cap {
        return BoundedText::whole(text);
    }
    BoundedText::cut(
        text.get(..text.floor_char_boundary(cap))
            .unwrap_or_default(),
        (text.len() as u64).into(),
    )
    .unwrap_or_else(|_| BoundedText::whole(""))
}
fn action(name: &str, v: &Value) -> (ToolKind, ToolAction) {
    let field = |k: &str| v[k].as_str().filter(|s| s.len() <= 4096);
    let line = |k: &str| u32::try_from(v[k].as_u64()?).ok();
    match name {
        "Bash" if v["command"].is_string() => (
            ToolKind::Execute,
            ToolAction::Shell {
                command: bounded(v["command"].as_str().unwrap_or_default(), 16384),
                folder: field("cwd").map(BoundedText::whole),
            },
        ),
        "Read" if field("file_path").is_some() => (
            ToolKind::Read,
            ToolAction::FileRead {
                path: field("file_path").unwrap_or_default().into(),
                lines: line("limit")
                    .and_then(|n| LineRange::new(line("offset").unwrap_or(1).max(1), n).ok()),
            },
        ),
        "Edit" | "Write" if field("file_path").is_some() => {
            let diff = v[if name == "Write" {
                "content"
            } else {
                "new_string"
            }]
            .as_str()
            .map(|new| {
                let old = v["old_string"].as_str();
                let len = old.map_or(0, str::len) + new.len();
                if len > 65536 {
                    FileDiff::Cut {
                        bytes: (len as u64).into(),
                    }
                } else {
                    FileDiff::Texts {
                        old: old.map(String::from),
                        new: new.into(),
                    }
                }
            });
            (
                ToolKind::Edit,
                ToolAction::FileChange {
                    changes: vec![FileChange {
                        path: BoundedText::whole(field("file_path").unwrap_or_default()),
                        change: FileChangeKind::Changed,
                        diff,
                    }],
                    omitted_changes: None,
                },
            )
        }
        "Glob" | "Grep" | "WebSearch" if field("pattern").or(field("query")).is_some() => (
            ToolKind::Search,
            ToolAction::Search {
                query: field("pattern")
                    .or(field("query"))
                    .unwrap_or_default()
                    .into(),
                over: match name {
                    "Glob" => SearchOver::FileNames,
                    "Grep" => SearchOver::FileContents,
                    _ => SearchOver::Web,
                },
            },
        ),
        "WebFetch" if field("url").is_some() => (
            ToolKind::Fetch,
            ToolAction::Fetch {
                url: field("url").unwrap_or_default().into(),
            },
        ),
        "Agent" | "Task" => (
            ToolKind::Other,
            ToolAction::SubAgent {
                description: field("description").map(String::from),
                child: None,
            },
        ),
        _ => {
            let len = v.to_string().len();
            (
                ToolKind::Other,
                ToolAction::Other {
                    input: if v.is_null() {
                        RawInput::NotReported
                    } else if len > 65536 {
                        RawInput::TooLarge {
                            bytes: (len as u64).into(),
                        }
                    } else {
                        RawInput::Value { value: v.clone() }
                    },
                },
            )
        }
    }
}
fn publish(
    out: &mut Vec<Observation>,
    item: SessionItem,
    family: Family,
    body: Body,
    update: bool,
    done: bool,
) {
    let item_id = item.item_id.clone();
    let correlation = ItemCorrelation {
        family,
        source_key: SourceItemKey::AgentNamed(item_id.clone()),
    };
    out.push(Observation::Event(if update {
        SessionEvent::ItemUpdated { item }
    } else {
        SessionEvent::ItemStarted { item }
    }));
    out.push(Observation::Item(TypedItemFact::Drafted {
        correlation: correlation.clone(),
        body,
    }));
    if done {
        out.push(Observation::Event(SessionEvent::ItemCompleted { item_id }));
        out.push(Observation::Item(TypedItemFact::Completed { correlation }));
    }
}
fn once(out: &mut Vec<Observation>, kind: Kind, text: String, family: Family, body: Body) {
    publish(
        out,
        SessionItem {
            item_id: uuid::Uuid::now_v7().to_string(),
            kind,
            text: Some(text),
        },
        family,
        body,
        false,
        true,
    );
}
fn usage(out: &mut Vec<Observation>, reading: UsageReading) {
    once(
        out,
        Kind::Usage,
        serde_json::to_string(&reading).unwrap_or_default(),
        Family::SessionNote,
        Body::Session(SessionBody::Usage { reading }),
    );
}
fn result(out: &mut Vec<Observation>, data: &Value) {
    for (key, metric) in [
        ("input_tokens", UsageMetric::InputTokens),
        ("output_tokens", UsageMetric::OutputTokens),
        ("cache_read_input_tokens", UsageMetric::CacheReadTokens),
        ("cache_creation_input_tokens", UsageMetric::CacheWriteTokens),
    ] {
        if let Some(count) = data["usage"].get(key).and_then(Value::as_u64) {
            usage(
                out,
                UsageReading {
                    metric,
                    scope: UsageScope::Turn,
                    amount: UsageAmount::Count {
                        value: count.into(),
                        capacity: None,
                    },
                },
            );
        }
    }
    if let (Ok(amount), Ok(currency)) = (data["total_cost_usd"].to_string().parse(), "USD".parse())
    {
        usage(
            out,
            UsageReading {
                metric: UsageMetric::Cost,
                scope: UsageScope::Session,
                amount: UsageAmount::Money { amount, currency },
            },
        );
    }
    if let Some(value) = data.get("structured_output").filter(|v| !v.is_null()) {
        let text = bounded(&value.to_string(), 65536).text().to_owned();
        once(
            out,
            Kind::AgentMessage,
            text.clone(),
            Family::AgentMessage,
            Body::Assistant(AssistantBody::Other {
                source_kind: "structured_output".into(),
                text: Some(text),
            }),
        );
    }
}
enum Speaker<'a> {
    User,
    Main,
    Subagent(&'a str),
}

// Use the tool name's 1 KiB short-field budget, reserving the longest tag
// so the same speaker appears in both text and thinking.
fn speaker_label(label: &str) -> &str {
    let budget = 1024 - "subagent::thinking".len();
    label
        .get(..label.floor_char_boundary(budget))
        .unwrap_or_default()
}

impl Projection {
    fn assistant<'a>(&'a self, parent: &'a str) -> Speaker<'a> {
        if parent.is_empty() {
            Speaker::Main
        } else {
            let label = self
                .subagents
                .get(parent)
                .map(String::as_str)
                .unwrap_or(parent);
            Speaker::Subagent(speaker_label(label))
        }
    }

    pub fn observe(&mut self, n: &Notification) -> Vec<Observation> {
        let mut out = vec![];
        let data = &n.params;
        let parent = data["parent_tool_use_id"].as_str().unwrap_or_default();
        match n.method {
            Notice::Partial => {
                let delta = data.pointer("/event/delta").unwrap_or(&Value::Null);
                let thinking = delta["type"] == "thinking_delta";
                let Some(chunk) = delta[if thinking { "thinking" } else { "text" }].as_str() else {
                    return out;
                };
                let index = data
                    .pointer("/event/index")
                    .and_then(Value::as_u64)
                    .unwrap_or(0);
                let draft = self.partials.entry((parent.to_owned(), thinking, index));
                let update = matches!(draft, std::collections::btree_map::Entry::Occupied(_));
                let partial = draft.or_insert_with(|| {
                    let first_seen = self.next_partial;
                    self.next_partial = first_seen.saturating_add(1);
                    PartialText::new(first_seen)
                });
                partial.append(chunk);
                let id = partial.id.clone();
                let text = partial.text();
                message(
                    &mut out,
                    self.assistant(parent),
                    thinking,
                    text,
                    Some(id),
                    update,
                    false,
                );
            }
            Notice::Replay | Notice::User | Notice::Assistant => {
                let content = data.pointer("/message/content").unwrap_or(&Value::Null);
                if let Some(text) = content.as_str() {
                    self.finish_message(&mut out, data["type"] == "user", parent, false, text)
                }
                let blocks = content.as_array().into_iter().flatten();
                let single = blocks
                    .clone()
                    .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
                    .take(2)
                    .count()
                    == 1;
                for block in blocks {
                    match block["type"].as_str() {
                        Some("tool_use" | "tool_result") => self.tool(
                            &mut out,
                            block,
                            if single {
                                &data["tool_use_result"]
                            } else {
                                &Value::Null
                            },
                        ),
                        Some("text") => {
                            if let Some(text) = block["text"].as_str() {
                                self.finish_message(
                                    &mut out,
                                    data["type"] == "user",
                                    parent,
                                    false,
                                    text,
                                )
                            }
                        }
                        Some("thinking") => {
                            if let Some(text) = block["thinking"].as_str() {
                                self.finish_message(&mut out, false, parent, true, text)
                            }
                        }
                        _ => {}
                    }
                }
            }
            Notice::Result => {
                // The key orders by parent and block, not by arrival. Finish
                // drafts that had no final block in the order they were placed.
                let mut remaining: Vec<_> =
                    std::mem::take(&mut self.partials).into_iter().collect();
                self.next_partial = 0;
                remaining.sort_unstable_by_key(|(_, draft)| draft.first_seen);
                for ((parent, thinking, _), partial) in remaining {
                    message(
                        &mut out,
                        self.assistant(&parent),
                        thinking,
                        partial.text(),
                        Some(partial.id),
                        true,
                        true,
                    );
                }
                result(&mut out, data);
            }
            Notice::RateLimit => {
                if let Some(status) = data.get("rate_limit_info") {
                    let text =
                        serde_json::json!({"_meta":{"_claude/rateLimit":status}}).to_string();
                    once(
                        &mut out,
                        Kind::Usage,
                        text.clone(),
                        Family::SessionNote,
                        Body::Session(SessionBody::Notice { text }),
                    );
                }
            }
            Notice::Compact | Notice::Progress | Notice::Task | Notice::Commands => {
                let text = bounded(&data.to_string(), 65536).text().to_owned();
                once(
                    &mut out,
                    Kind::Notice,
                    text.clone(),
                    Family::SessionNote,
                    Body::Session(SessionBody::Notice { text }),
                );
            }
            Notice::Init
            | Notice::ConversationReset
            | Notice::StateChanged
            | Notice::Approval
            | Notice::Question
            | Notice::Withdrawn
            | Notice::Unauthorized
            | Notice::ForkCreated
            | Notice::ForkDeleted
            | Notice::Ended => {}
        }
        out
    }
    fn finish_message(
        &mut self,
        out: &mut Vec<Observation>,
        user: bool,
        parent: &str,
        thinking: bool,
        text: &str,
    ) {
        let key = self
            .partials
            .keys()
            .find(|(tool, t, _)| !user && tool == parent && *t == thinking)
            .cloned();
        let id = key
            .and_then(|k| self.partials.remove(&k))
            .map(|partial| partial.id);
        let update = id.is_some();
        let speaker = if user {
            Speaker::User
        } else {
            self.assistant(parent)
        };
        message(
            out,
            speaker,
            thinking,
            bounded(text, 65536),
            id,
            update,
            true,
        )
    }
    fn tool(&mut self, out: &mut Vec<Observation>, b: &Value, raw: &Value) {
        let done = b["type"] == "tool_result";
        let Some(id) = b[if done { "tool_use_id" } else { "id" }].as_str() else {
            return;
        };
        if !done && matches!(b["name"].as_str(), Some("Agent" | "Task")) {
            let input = &b["input"];
            let label = ["subagent_type", "description"]
                .into_iter()
                .filter_map(|key| input.get(key)?.as_str())
                .find(|label| !label.trim().is_empty())
                .unwrap_or(id);
            self.subagents
                .insert(id.to_owned(), speaker_label(label).to_owned());
        }
        let existing = self.tools.remove(id);
        let update = existing.is_some();
        let mut call = existing.unwrap_or_else(|| {
            let name = b["name"].as_str();
            let (kind, action) = action(name.unwrap_or_default(), &b["input"]);
            ToolCall {
                source_name: name.map(|s| bounded(s, 1024)),
                title: name.map(|s| bounded(s, 1024)),
                kind,
                action,
                state: ToolState::Running {
                    output_so_far: None,
                },
                locations: vec![],
                omitted_locations: None,
            }
        });
        let mut status = ToolCallStatus::InProgress;
        if done {
            let output = if raw.is_null() { &b["content"] } else { raw };
            let output = (!output.is_null()).then(|| {
                bounded(
                    &output
                        .as_str()
                        .map_or_else(|| output.to_string(), String::from),
                    65536,
                )
            });
            let exit_code = raw["exitCode"].as_i64().and_then(|v| i32::try_from(v).ok());
            if b["is_error"] == true {
                status = ToolCallStatus::Failed;
                call.state = ToolState::Failed {
                    output,
                    exit_code,
                    message: None,
                }
            } else {
                status = ToolCallStatus::Completed;
                call.state = ToolState::Completed { output, exit_code }
            }
        } else {
            self.tools.insert(id.to_string(), call.clone());
        }
        let item = SessionItem {
            item_id: id.into(),
            kind: Kind::ToolCall {
                tool_kind: call
                    .source_name
                    .as_ref()
                    .map_or("Other", BoundedText::text)
                    .into(),
                status,
            },
            text: Some(bounded(&b.to_string(), 65536).text().into()),
        };
        publish(
            out,
            item,
            Family::ToolCall,
            Body::Assistant(AssistantBody::ToolCall {
                call: Box::new(call),
            }),
            update,
            done,
        );
    }
}
fn message(
    out: &mut Vec<Observation>,
    speaker: Speaker<'_>,
    thinking: bool,
    text: BoundedText,
    id: Option<String>,
    update: bool,
    done: bool,
) {
    let flat = text.text().to_owned();
    let (kind, family, body) = match speaker {
        Speaker::User => (
            Kind::UserMessage,
            Family::UserMessage,
            Body::User(UserBody::Message {
                text,
                sender: String::new(),
                display_alias: None,
                body_ref: None,
            }),
        ),
        Speaker::Main | Speaker::Subagent(_) => {
            let (kind, family) = if thinking {
                (Kind::AgentThought, Family::AgentThought)
            } else {
                (Kind::AgentMessage, Family::AgentMessage)
            };
            let body = if let Speaker::Subagent(name) = speaker {
                let suffix = if thinking { ":thinking" } else { "" };
                AssistantBody::Other {
                    source_kind: format!("subagent:{name}{suffix}"),
                    text: Some(flat.clone()),
                }
            } else if thinking {
                AssistantBody::Thinking { text }
            } else {
                AssistantBody::Message { text }
            };
            (kind, family, Body::Assistant(body))
        }
    };
    publish(
        out,
        SessionItem {
            item_id: id.unwrap_or_else(|| uuid::Uuid::now_v7().to_string()),
            kind,
            text: Some(flat),
        },
        family,
        body,
        update,
        done,
    )
}
#[cfg(test)]
#[path = "item_projection_test.rs"]
mod tests;
