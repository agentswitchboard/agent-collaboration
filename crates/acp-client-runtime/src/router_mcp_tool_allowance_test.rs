//! Oracle: D84 (Router tools usable in Antigravity) and the commission's
//! scope: strictly the Router-injected MCP servers, never a wildcard. The
//! direct calls follow agy 1.5.20 (e-antigravity-real-session.md step 8).
//! The adapter suite replays the 1.5.32 dispatcher through this runtime.
use super::*;
use agent_client_protocol::schema::v1::{ToolCallId, ToolCallUpdateFields};

/// Names MCP calls `mcp_<server>_<tool>`, titled `Run …`, as Antigravity does.
struct PrefixedNames;

impl crate::ProviderBehavior for PrefixedNames {
    fn initialization_authentication(&self) -> crate::ProviderInitializationAuthentication {
        crate::ProviderInitializationAuthentication::NotRequested
    }
    fn can_reuse_setting_confirmation(
        &self,
        _kind: provider_session_machines::ProviderSettingKind,
    ) -> bool {
        false
    }
    fn model_metadata_source(&self) -> crate::ModelMetadataSource {
        crate::ModelMetadataSource::Unavailable
    }
    fn decode_model_metadata(
        &self,
        _value: &serde_json::Value,
    ) -> provider_session_machines::ModelReasoningMetadata {
        provider_session_machines::ModelReasoningMetadata::Unknown(
            provider_session_machines::ModelReasoningUnknown::UnsupportedSource,
        )
    }
    fn auto_permission_mode(&self) -> crate::AutoPermissionMode {
        crate::AutoPermissionMode::UNREALIZED
    }
    fn observe(
        &self,
        _update: crate::ProviderUpdate,
    ) -> Result<crate::ProviderFacts, crate::ProviderError> {
        Ok(crate::ProviderFacts::default())
    }
    fn prepare(
        &self,
        submission: session_event_model::ProviderSubmission,
    ) -> Result<Vec<session_event_model::PromptContent>, crate::ProviderError> {
        Ok(submission.content)
    }
    fn compact(&self) -> Result<crate::PreparedCompact, crate::ProviderError> {
        Err(crate::ProviderError::Unsupported)
    }
    fn matches_router_mcp_tool_call(
        &self,
        candidate: RouterMcpToolCallCandidate<'_>,
        server: &str,
        tool: &str,
    ) -> bool {
        candidate.kind == RouterMcpToolCallKind::Other
            && candidate.name == format!("mcp_{server}_{tool}")
            && candidate.title == format!("Run mcp_{server}_{tool}")
    }
}

fn catalog() -> Vec<RouterMcpTool> {
    [
        ("router-session", "endpoints_list"),
        ("router-session", "session_inspect"),
        ("router-workspace", "inbox_fetch"),
    ]
    .map(|(server, tool)| RouterMcpTool {
        server: server.to_owned(),
        tool: tool.to_owned(),
    })
    .to_vec()
}

/// A tool call as agy 1.5.20 sends it in `session/request_permission`
/// (e-antigravity-real-session.md step 8): kind other, `name`, `title`,
/// `rawInput` an object, no locations or content.
fn agy_call(name: &str) -> ToolCallUpdate {
    ToolCallUpdate::new(
        ToolCallId::new("call_1"),
        ToolCallUpdateFields::new()
            .kind(ToolKind::Other)
            .name(name.to_owned())
            .title(format!("Run {name}"))
            .raw_input(serde_json::json!({"toolSummary": "list endpoints"})),
    )
}

fn allow_and_deny() -> Vec<PermissionOption> {
    vec![
        PermissionOption::new("allow", "Allow", PermissionOptionKind::AllowOnce),
        PermissionOption::new("deny", "Deny", PermissionOptionKind::RejectOnce),
    ]
}

fn answer(call: &ToolCallUpdate) -> Option<PermissionOptionId> {
    router_mcp_tool_allowance(call, &allow_and_deny(), &catalog(), &PrefixedNames)
}

#[test]
fn an_exact_router_tool_is_allowed_once() {
    assert_eq!(
        answer(&agy_call("mcp_router-session_endpoints_list")),
        Some(PermissionOptionId::new("allow"))
    );
    assert_eq!(
        answer(&agy_call("mcp_router-workspace_inbox_fetch")),
        Some(PermissionOptionId::new("allow"))
    );
}

#[test]
fn a_provider_without_an_mcp_matcher_always_asks() {
    let call = agy_call("mcp_router-session_endpoints_list");
    let option = router_mcp_tool_allowance(
        &call,
        &allow_and_deny(),
        &catalog(),
        &crate::test_behavior::ClaudeLikeAutoBehavior,
    );

    assert_eq!(option, None);
}

#[test]
fn a_name_outside_the_closed_catalog_asks() {
    for name in [
        // A server name that only starts like a Router server.
        "mcp_router-session_evil_endpoints_list",
        // Junk after an exact tool name.
        "mcp_router-session_endpoints_list; rm -rf",
        "mcp_router-session_endpoints_listx",
        // A tool the Router does not serve on that server.
        "mcp_router-session_nonexistent",
        "mcp_router-session_inbox_fetch",
        // A third-party server.
        "mcp_github_create_issue",
    ] {
        assert_eq!(answer(&agy_call(name)), None, "{name}");
    }
}

#[test]
fn a_title_that_does_not_match_its_name_asks() {
    let mut call = agy_call("mcp_router-session_endpoints_list");
    call.fields.title = Some("Run mcp_router-session_session_inspect".to_owned());

    assert_eq!(answer(&call), None);
}

#[test]
fn anything_but_the_shape_of_an_mcp_call_asks() {
    let exact = "mcp_router-session_endpoints_list";
    let mut execute = agy_call(exact);
    execute.fields.kind = Some(ToolKind::Execute);
    let mut with_location = agy_call(exact);
    with_location.fields.locations = Some(vec![
        agent_client_protocol::schema::v1::ToolCallLocation::new("/etc/passwd"),
    ]);
    let mut with_content = agy_call(exact);
    with_content.fields.content = Some(vec!["text".to_owned().into()]);
    let mut raw_string = agy_call(exact);
    raw_string.fields.raw_input = Some(serde_json::json!("rm -rf /"));
    let mut no_name = agy_call(exact);
    no_name.fields.name = None;
    let mut no_title = agy_call(exact);
    no_title.fields.title = None;

    for (case, call) in [
        ("execute", execute),
        ("locations", with_location),
        ("content", with_content),
        ("raw string", raw_string),
        ("no name", no_name),
        ("no title", no_title),
    ] {
        assert_eq!(answer(&call), None, "{case}");
    }
}

#[test]
fn no_catalog_or_no_single_allow_once_asks() {
    let router_tool = agy_call("mcp_router-session_endpoints_list");
    let two_allows = vec![
        PermissionOption::new("once", "Allow", PermissionOptionKind::AllowOnce),
        PermissionOption::new("again", "Allow", PermissionOptionKind::AllowOnce),
    ];
    let remember = vec![PermissionOption::new(
        "always",
        "Always",
        PermissionOptionKind::AllowAlways,
    )];

    assert_eq!(
        router_mcp_tool_allowance(&router_tool, &allow_and_deny(), &[], &PrefixedNames),
        None
    );
    assert_eq!(
        router_mcp_tool_allowance(&router_tool, &two_allows, &catalog(), &PrefixedNames),
        None
    );
    assert_eq!(
        router_mcp_tool_allowance(&router_tool, &remember, &catalog(), &PrefixedNames),
        None
    );
}

#[test]
fn a_call_without_raw_input_asks() {
    let mut call = agy_call("mcp_router-session_endpoints_list");
    call.fields.raw_input = None;

    assert_eq!(answer(&call), None);
}
