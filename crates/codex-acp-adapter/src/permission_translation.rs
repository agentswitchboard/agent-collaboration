//! Translate validated Codex callbacks directly into custody offers and exact native replies.
use crate::NativeAnswerTable;
use approval_request_protocol::{
    ApprovalOffer, DESCRIPTION_MAX_CHARACTERS, Description, Label, OfferedOption, OfferedOptionId,
    OfferedOptions, OptionEffect, OptionLifetime, SUBJECT_MAX_CHARACTERS, Subject,
    TITLE_MAX_CHARACTERS, Title, TransientOptionStorage,
};
use serde_json::{Value, json};

type Translation = Result<NativeAnswerTable, &'static str>;
const UNSUPPORTED: &str = "Approval request cannot be represented exactly";

pub(crate) fn translate(method: &str, params: &Value) -> Translation {
    match method {
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            operation(method, params)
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
                None => crate::question_translation::form(params)
                    .ok_or("Form cannot be represented exactly"),
                _ => Err(UNSUPPORTED),
            }
        }
        _ => Err(UNSUPPORTED),
    }
}

pub(crate) fn clip(text: String, maximum: usize) -> String {
    if text.chars().nth(maximum).is_none() {
        return text;
    }
    let mut kept: String = text.chars().take(maximum.saturating_sub(1)).collect();
    kept.push('…');
    kept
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
    title: String,
    description: String,
    subject: String,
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
    let offer = ApprovalOffer {
        title: Title::new(clip(title, TITLE_MAX_CHARACTERS)).map_err(|_| UNSUPPORTED)?,
        description: (!description.is_empty())
            .then(|| Description::new(clip(description, DESCRIPTION_MAX_CHARACTERS)))
            .transpose()
            .map_err(|_| UNSUPPORTED)?,
        subject: Some(
            Subject::new(clip(subject, SUBJECT_MAX_CHARACTERS)).map_err(|_| UNSUPPORTED)?,
        ),
        options: OfferedOptions::new(options).map_err(|_| UNSUPPORTED)?,
    };
    NativeAnswerTable::approval(offer, responses).ok_or(UNSUPPORTED)
}

fn operation(method: &str, params: &Value) -> Translation {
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
    let subject = params
        .get("command")
        .or_else(|| params.get("grantRoot"))
        .and_then(Value::as_str)
        .unwrap_or(title);
    let description = details(
        params,
        &[
            ("command", "Command"),
            ("cwd", "Working directory"),
            ("grantRoot", "Requested write root"),
            ("networkApprovalContext", "Network request"),
            ("additionalPermissions", "Additional permissions"),
            ("environmentId", "Environment"),
            ("reason", "Reason"),
        ],
    );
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
    approval(title.into(), description, subject.into(), choices)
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
        "Grant additional permissions".into(),
        description,
        requested.to_string(),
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
    let mut description = details(
        params,
        &[("message", "Request"), ("environmentId", "Environment")],
    );
    if let Some(args) = params.pointer("/_meta/tool_params") {
        description.push_str(&format!("\nArguments: {args}"));
    }
    approval(
        format!("Run {server}/{name}"),
        description,
        format!("{server}/{name}"),
        choices,
    )
}
