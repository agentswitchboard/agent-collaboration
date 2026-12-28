//! Translate validated Codex callbacks directly into custody offers and exact native replies.
use crate::native_answer_table::NativeAnswerTable;
use approval_request_protocol::{
    Label, Location, OfferedOption, OfferedOptionId, OfferedOptions, OptionEffect, OptionLifetime,
    ProposedChange, ToolInput, ToolKind, ToolRequestOffer, ToolRequestOfferFields,
    TransientOptionStorage,
};
use serde::Deserialize;
use serde_json::{Value, json};

type Translation = Result<NativeAnswerTable, &'static str>;
const UNSUPPORTED: &str = "Approval request cannot be represented exactly";

#[derive(Deserialize)]
pub(crate) struct FileChange {
    path: String,
    kind: PatchChangeKind,
    diff: String,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum PatchChangeKind {
    Add,
    Delete,
    Update { move_path: Option<String> },
}

pub(crate) fn translate(method: &str, params: &Value, changes: &[FileChange]) -> Translation {
    match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            operation(method, params, changes)
        }
        "item/permissions/requestApproval" => permissions(params),
        "item/tool/requestUserInput" => crate::question_translation::questions(params)
            .ok_or("Question cannot be represented exactly"),
        "mcpServer/elicitation/request"
            if params.get("mode").and_then(Value::as_str) == Some("form") =>
        {
            match params
                .pointer("/_meta/codex_approval_kind")
                .and_then(Value::as_str)
            {
                Some("mcp_tool_call") => tool(params),
                None => crate::question_translation::form(params),
                _ => Err(UNSUPPORTED),
            }
        }
        _ => Err(UNSUPPORTED),
    }
}

fn details(params: &Value, fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .filter_map(|(key, label)| {
            let value = params.get(*key).filter(|v| !v.is_null())?;
            let text = match value {
                Value::String(text) => text.clone(),
                _ => serde_json::to_string_pretty(value).ok()?,
            };
            Some(format!("{label}: {text}"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

struct Choice {
    label: &'static str,
    lifetime: OptionLifetime,
    response: Value,
    effect: OptionEffect,
}

impl Choice {
    fn once(response: Value) -> Self {
        Self {
            label: "Allow once",
            lifetime: OptionLifetime::ThisRequest {},
            response,
            effect: OptionEffect::Allow,
        }
    }
    fn session(response: Value) -> Self {
        Self {
            label: "Allow for this Codex session",
            lifetime: OptionLifetime::ThisSession {
                kept: TransientOptionStorage::AgentMemory,
            },
            response,
            effect: OptionEffect::Allow,
        }
    }
    fn decline(response: Value) -> Self {
        Self {
            label: "Deny",
            lifetime: OptionLifetime::ThisRequest {},
            response,
            effect: OptionEffect::Decline,
        }
    }
}

fn approval(
    params: &Value,
    title: String,
    kind: ToolKind,
    tool: Option<String>,
    description: String,
    files: &[FileChange],
    choices: Vec<Choice>,
) -> Translation {
    let mut options = Vec::new();
    let mut responses = Vec::new();
    for choice in choices {
        let ordinal = u8::try_from(options.len() + 1).map_err(|_| UNSUPPORTED)?;
        options.push(OfferedOption {
            id: OfferedOptionId::new(ordinal).map_err(|_| UNSUPPORTED)?,
            label: Label::new(choice.label).map_err(|_| UNSUPPORTED)?,
            effect: choice.effect,
            lasts: choice.lifetime,
        });
        responses.push(choice.response);
    }
    let mut locations = Vec::new();
    let mut changes = Vec::new();
    let mut texts = Vec::new();
    if !description.is_empty() {
        texts.push(description);
    }
    if kind == ToolKind::Execute
        && let Some(path) = params.get("cwd").and_then(Value::as_str)
    {
        locations.push(Location {
            path: path.to_owned(),
            line: None,
        });
    }
    if kind == ToolKind::Edit && files.is_empty() {
        texts.push("Codex did not say which files".into());
    }
    for file in files {
        let path = &file.path;
        locations.push(Location {
            path: path.clone(),
            line: None,
        });
        match &file.kind {
            PatchChangeKind::Add => changes.push(ProposedChange {
                path: path.clone(),
                old_text: None,
                new_text: file.diff.clone(),
            }),
            PatchChangeKind::Delete => texts.push(format!("{path} deleted\n{}", file.diff)),
            PatchChangeKind::Update { move_path } => {
                let action = move_path
                    .as_ref()
                    .map_or_else(|| "changed".to_owned(), |to| format!("moved to {to}"));
                texts.push(format!("{path} {action}\n{}", file.diff));
            }
        }
    }
    let offer = ToolRequestOffer::new(ToolRequestOfferFields {
        title,
        tool,
        kind,
        input: ToolInput::Reported {
            json: params.to_string(),
        },
        changes,
        texts,
        locations,
        attachments: Vec::new(),
        options: OfferedOptions::new(options).map_err(|_| UNSUPPORTED)?,
    })
    .map_err(|_| "Approval request is too large to send")?;
    NativeAnswerTable::approval(offer, responses).ok_or(UNSUPPORTED)
}

fn operation(method: &str, params: &Value, changes: &[FileChange]) -> Translation {
    let kind = params.get("kind").and_then(Value::as_str);
    if kind == Some("humanCommand") {
        return Err("A human decision is required");
    }
    let title = if method == "item/fileChange/requestApproval" {
        "Apply file changes"
    } else if kind == Some("writeStdin") {
        "Write to command input"
    } else {
        "Execute command"
    };
    let file = method == "item/fileChange/requestApproval";
    let defaults = [json!("accept"), json!("acceptForSession"), json!("decline")];
    let decisions = match params.get("availableDecisions") {
        None | Some(Value::Null) => defaults.as_slice(),
        Some(Value::Array(items)) => items.as_slice(),
        _ => return Err(UNSUPPORTED),
    };
    if !decisions.iter().any(|d| d == "accept") {
        return Err("Codex did not offer one-time approval");
    }
    let mut choices = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for name in decisions
        .iter()
        .filter_map(Value::as_str)
        .chain(["decline"])
    {
        if !seen.insert(name) {
            continue;
        }
        // Never turn an agent decision into a permanent policy change or turn cancellation.
        let choice = match name {
            "accept" => Choice::once(json!({"decision":"accept"})),
            "acceptForSession" => Choice::session(json!({"decision":"acceptForSession"})),
            "decline" => Choice::decline(json!({"decision":"decline"})),
            _ => continue,
        };
        choices.push(choice);
    }
    approval(
        params,
        title.into(),
        if file {
            ToolKind::Edit
        } else {
            ToolKind::Execute
        },
        None,
        if file {
            details(
                params,
                &[("reason", "Reason"), ("grantRoot", "Requested write root")],
            )
        } else {
            String::new()
        },
        if file { changes } else { &[] },
        choices,
    )
}

fn permissions(params: &Value) -> Translation {
    let requested = params
        .get("permissions")
        .filter(|p| p.is_object())
        .ok_or(UNSUPPORTED)?;
    let description = details(
        params,
        &[
            ("permissions", "Requested permissions"),
            ("cwd", "Working directory"),
            ("environmentId", "Environment"),
            ("reason", "Reason"),
        ],
    );
    approval(
        params,
        "Grant additional permissions".into(),
        ToolKind::Other,
        None,
        description,
        &[],
        vec![
            Choice {
                label: "Allow for this turn",
                lifetime: OptionLifetime::ThisTurn {
                    kept: TransientOptionStorage::AgentMemory,
                },
                effect: OptionEffect::Allow,
                response: json!({"permissions":requested,"scope":"turn"}),
            },
            Choice::session(json!({"permissions":requested,"scope":"session"})),
            Choice::decline(json!({"permissions":{},"scope":"turn"})),
        ],
    )
}

fn tool(params: &Value) -> Translation {
    let server = params
        .get("serverName")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(UNSUPPORTED)?;
    let name = params
        .pointer("/_meta/tool_name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(UNSUPPORTED)?;
    let mut choices = vec![Choice::once(json!({"action":"accept"}))];
    let session = match params.pointer("/_meta/persist") {
        Some(Value::String(value)) => value == "session",
        Some(Value::Array(values)) => values.iter().any(|v| v == "session"),
        _ => false,
    };
    if session {
        choices.push(Choice::session(
            json!({"action":"accept","_meta":{"persist":"session"}}),
        ));
    }
    choices.push(Choice::decline(json!({"action":"decline"})));
    approval(
        params,
        format!("Run {server}/{name}"),
        ToolKind::Other,
        Some(format!("{server}/{name}")),
        String::new(),
        &[],
        choices,
    )
}
