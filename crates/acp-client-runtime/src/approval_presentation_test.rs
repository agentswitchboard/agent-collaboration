use super::*;
use agent_client_protocol::schema::v1::{
    Content, TextContent, ToolCallId, ToolCallUpdateFields, ToolKind,
};
use serde_json::json;

#[test]
fn canonical_description_is_bounded_and_redacts_named_secrets() {
    let tool_call = ToolCallUpdate::new(
        ToolCallId::new("tool-1"),
        ToolCallUpdateFields::new()
            .name("Bash")
            .title("echo approved")
            .kind(ToolKind::Execute)
            .raw_input(json!({
                "command":"echo safe TOKEN=do-not-store --password hunter2",
                "description":"Not in allowlist: echo safe",
                "api_key":"secret-value",
                "nested":{"private":"value"}
            }))
            .content(vec![ToolCallContent::Content(Content::new(
                ContentBlock::Text(TextContent::new("Not in allowlist: echo safe")),
            ))]),
    );

    let reviewed = reviewed_approval_fields(&tool_call);
    assert_eq!(reviewed.title, "echo approved");
    let description = reviewed.description.expect("reviewed description");
    assert!(description.contains("TOKEN=[redacted]"));
    assert!(description.contains("--password [redacted]"));
    assert!(!description.contains("do-not-store"));
    assert!(!description.contains("hunter2"));
    assert!(description.contains("Not in allowlist: echo safe"));
    assert!(matches!(
        reviewed.subject,
        Some(ApprovalSubject::ToolCall { .. })
    ));
}
