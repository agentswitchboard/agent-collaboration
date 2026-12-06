//! Bounded, reviewed ACP permission details for canonical approval requests.
//!
//! Reviewed means allowlisted: only the tool title or name, its kind, the top-level scalar
//! arguments named in `is_reviewed_argument_name`, and plain text content are carried. Text is
//! passed through as the agent sent it; this module never rewrites or redacts it.

use agent_client_protocol::schema::v1::{ContentBlock, ToolCallContent, ToolCallUpdate};
use serde_json::Value;
use session_event_model::{ApprovalSubject, ApprovalToolCallSubject};

const MAX_TOOL_NAME_CHARS: usize = 100;
const MAX_TITLE_CHARS: usize = 200;
const MAX_KIND_CHARS: usize = 64;
const MAX_ARGUMENTS: usize = 8;
const MAX_ARGUMENT_NAME_CHARS: usize = 64;
const MAX_ARGUMENT_VALUE_CHARS: usize = 512;
const MAX_PERMISSION_DETAILS: usize = 8;
const MAX_PERMISSION_DETAIL_CHARS: usize = 512;

pub(crate) struct ReviewedApprovalFields {
    pub title: String,
    pub description: Option<String>,
    pub subject: Option<ApprovalSubject>,
}

/// Extracts reviewed permission fields, clipping each text and entry list to its display bound.
pub(crate) fn reviewed_approval_fields(tool_call: &ToolCallUpdate) -> ReviewedApprovalFields {
    build_reviewed_approval_fields(tool_call, true)
}

/// Extracts reviewed permission fields WITHOUT truncating any text or dropping entries, so
/// strict approval-protocol validation refuses oversized offers instead of clipping.
pub(crate) fn reviewed_approval_fields_untruncated(
    tool_call: &ToolCallUpdate,
) -> ReviewedApprovalFields {
    build_reviewed_approval_fields(tool_call, false)
}

fn build_reviewed_approval_fields(
    tool_call: &ToolCallUpdate,
    truncate: bool,
) -> ReviewedApprovalFields {
    let fields = &tool_call.fields;
    let title = fields
        .title
        .as_deref()
        .map(|value| maybe_bound_text(value, truncate.then_some(MAX_TITLE_CHARS)))
        .or_else(|| {
            fields
                .name
                .as_deref()
                .map(|value| maybe_bound_text(value, truncate.then_some(MAX_TOOL_NAME_CHARS)))
        })
        .unwrap_or_else(|| "Agent permission request".to_owned());
    let kind = fields
        .kind
        .map(|kind| maybe_bound_text(&format!("{kind:?}"), truncate.then_some(MAX_KIND_CHARS)))
        .unwrap_or_else(|| "Other".to_owned());
    let arguments = fields
        .raw_input
        .as_ref()
        .map(|raw| safe_arguments(raw, truncate))
        .unwrap_or_default();
    let mut details = arguments
        .into_iter()
        .map(|(name, value)| format!("{name}: {value}"))
        .collect::<Vec<_>>();
    details.extend(
        fields
            .content
            .as_deref()
            .map(|content| permission_text(content, truncate))
            .unwrap_or_default(),
    );
    ReviewedApprovalFields {
        title: title.clone(),
        description: (!details.is_empty()).then(|| details.join("\n")),
        subject: Some(ApprovalSubject::ToolCall {
            tool_call: ApprovalToolCallSubject {
                tool_call_id: tool_call.tool_call_id.0.to_string(),
                kind,
                title,
            },
        }),
    }
}

fn safe_arguments(raw_input: &Value, truncate: bool) -> Vec<(String, String)> {
    let Some(arguments) = raw_input.as_object() else {
        return Vec::new();
    };
    let iter = arguments.iter().filter_map(|(name, value)| {
        if !is_reviewed_argument_name(name) {
            return None;
        }
        let value = match value {
            Value::String(value) => {
                maybe_bound_text(value, truncate.then_some(MAX_ARGUMENT_VALUE_CHARS))
            }
            Value::Number(value) => value.to_string(),
            Value::Bool(value) => value.to_string(),
            Value::Null | Value::Array(_) | Value::Object(_) => return None,
        };
        Some((
            maybe_bound_text(name, truncate.then_some(MAX_ARGUMENT_NAME_CHARS)),
            value,
        ))
    });
    if truncate {
        iter.take(MAX_ARGUMENTS).collect()
    } else {
        iter.collect()
    }
}

fn permission_text(content: &[ToolCallContent], truncate: bool) -> Vec<String> {
    let iter = content.iter().filter_map(|item| match item {
        ToolCallContent::Content(content) => match &content.content {
            ContentBlock::Text(text) => Some(maybe_bound_text(
                &text.text,
                truncate.then_some(MAX_PERMISSION_DETAIL_CHARS),
            )),
            ContentBlock::Image(_)
            | ContentBlock::Audio(_)
            | ContentBlock::ResourceLink(_)
            | ContentBlock::Resource(_) => None,
            _ => None,
        },
        ToolCallContent::Diff(_) | ToolCallContent::Terminal(_) => None,
        _ => None,
    });
    if truncate {
        iter.take(MAX_PERMISSION_DETAILS).collect()
    } else {
        iter.collect()
    }
}

fn is_reviewed_argument_name(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "command"
            | "cmd"
            | "path"
            | "file"
            | "file_path"
            | "filepath"
            | "pattern"
            | "query"
            | "description"
            | "url"
    )
}

fn maybe_bound_text(value: &str, maximum_chars: Option<usize>) -> String {
    match maximum_chars {
        Some(limit) => value.chars().take(limit).collect(),
        None => value.to_owned(),
    }
}

#[cfg(test)]
#[path = "approval_presentation_test.rs"]
mod tests;
