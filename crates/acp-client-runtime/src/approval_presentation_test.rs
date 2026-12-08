use std::collections::BTreeSet;

use super::*;
use agent_client_protocol::schema::v1::{
    Content, TextContent, ToolCallId, ToolCallUpdateFields, ToolKind,
};
use serde_json::json;

const COMMAND_WITH_CREDENTIAL_SHAPES: &str = "curl -H Authorization=Bearer-abc TOKEN=keep-me --password hunter2 https://example.com/a?token=xyz";
const URL_WITH_QUERY_TOKEN: &str = "https://example.com/path?api_key=raw-value";

fn tool_call_with_allowlisted_and_omitted_arguments() -> ToolCallUpdate {
    ToolCallUpdate::new(
        ToolCallId::new("tool-1"),
        ToolCallUpdateFields::new()
            .name("Bash")
            .title("fetch https://example.com/?secret=s1")
            .kind(ToolKind::Execute)
            .raw_input(json!({
                "command": COMMAND_WITH_CREDENTIAL_SHAPES,
                "url": URL_WITH_QUERY_TOKEN,
                "description": "List the directory",
                "api_key": "not-allowlisted-value",
                "nested": {"command": "nested-command-value"},
                "file": {"path": "nested-path-value"},
                "query": ["array-query-value"],
                "pattern": null
            }))
            .content(vec![ToolCallContent::Content(Content::new(
                ContentBlock::Text(TextContent::new("Run with password=open-text")),
            ))]),
    )
}

fn description_lines(description: &str) -> BTreeSet<&str> {
    description.lines().collect()
}

#[test]
fn allowlisted_fields_pass_through_verbatim_and_unlisted_or_nested_fields_are_omitted() {
    let tool_call = tool_call_with_allowlisted_and_omitted_arguments();

    for reviewed in [
        reviewed_approval_fields(&tool_call),
        reviewed_approval_fields_untruncated(&tool_call),
    ] {
        assert_eq!(reviewed.title, "fetch https://example.com/?secret=s1");
        let description = reviewed.description.expect("reviewed description");
        let expected_command = format!("command: {COMMAND_WITH_CREDENTIAL_SHAPES}");
        let expected_url = format!("url: {URL_WITH_QUERY_TOKEN}");
        assert_eq!(
            description_lines(&description),
            BTreeSet::from([
                expected_command.as_str(),
                expected_url.as_str(),
                "description: List the directory",
                "Run with password=open-text",
            ])
        );
        assert!(!description.contains("[redacted"));
        for omitted in [
            "api_key:",
            "not-allowlisted-value",
            "nested-command-value",
            "nested-path-value",
            "array-query-value",
            "pattern:",
        ] {
            assert!(
                !description.contains(omitted),
                "{omitted} must be omitted from {description}"
            );
        }
        let Some(ApprovalSubject::ToolCall { tool_call: subject }) = reviewed.subject else {
            panic!("expected a tool-call subject");
        };
        assert_eq!(subject.kind, "Execute");
        assert_eq!(subject.title, "fetch https://example.com/?secret=s1");
    }
}

#[test]
fn bounded_fields_clip_long_values_while_untruncated_fields_keep_them_whole() {
    let long_command = "x".repeat(MAX_ARGUMENT_VALUE_CHARS + 10);
    let tool_call = ToolCallUpdate::new(
        ToolCallId::new("tool-2"),
        ToolCallUpdateFields::new()
            .title("t".repeat(MAX_TITLE_CHARS + 10))
            .kind(ToolKind::Execute)
            .raw_input(json!({"command": long_command})),
    );

    let bounded = reviewed_approval_fields(&tool_call);
    assert_eq!(bounded.title.chars().count(), MAX_TITLE_CHARS);
    assert_eq!(
        bounded.description.as_deref(),
        Some(format!("command: {}", "x".repeat(MAX_ARGUMENT_VALUE_CHARS)).as_str())
    );

    let untruncated = reviewed_approval_fields_untruncated(&tool_call);
    assert_eq!(untruncated.title.chars().count(), MAX_TITLE_CHARS + 10);
    assert_eq!(
        untruncated.description.as_deref(),
        Some(format!("command: {long_command}").as_str())
    );
}
