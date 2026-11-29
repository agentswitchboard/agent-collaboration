//! Oracle: D84 (Router tools usable in Antigravity) and the commission's
//! scope: strictly the Router-injected MCP servers, never a wildcard. The
//! request shapes are agy's (e-antigravity-real-session.md step 8): kind
//! `other`, title `Run mcp_<server>_<tool>`, options Allow / Deny once.
use super::*;
use agent_client_protocol::schema::v1::{ToolCallId, ToolCallUpdateFields};

/// Reads `Run mcp_<server>_<tool>`, as Antigravity titles its MCP calls.
struct PrefixedTitles;

impl crate::ProviderBehavior for PrefixedTitles {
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
    fn mcp_tool_server_in_title<'servers>(
        &self,
        title: &str,
        servers: &'servers [String],
    ) -> Option<&'servers str> {
        let tool = title.strip_prefix("Run mcp_")?;
        servers
            .iter()
            .find(|server| {
                tool.strip_prefix(server.as_str())
                    .is_some_and(|rest| rest.len() > 1 && rest.starts_with('_'))
            })
            .map(String::as_str)
    }
}

fn request(kind: ToolKind, title: &str) -> ToolCallUpdate {
    ToolCallUpdate::new(
        ToolCallId::new("call_1"),
        ToolCallUpdateFields::new()
            .kind(kind)
            .title(title.to_owned()),
    )
}

fn allow_and_deny() -> Vec<PermissionOption> {
    vec![
        PermissionOption::new("allow", "Allow", PermissionOptionKind::AllowOnce),
        PermissionOption::new("deny", "Deny", PermissionOptionKind::RejectOnce),
    ]
}

fn injected() -> Vec<String> {
    ["router-session", "router-coordination", "router-workspace"]
        .map(str::to_owned)
        .to_vec()
}

#[test]
fn a_router_injected_mcp_tool_is_allowed_once() {
    let answer = router_mcp_tool_allowance(
        &request(ToolKind::Other, "Run mcp_router-session_inbox_fetch"),
        &allow_and_deny(),
        &injected(),
        &PrefixedTitles,
    );

    assert_eq!(answer, Some(PermissionOptionId::new("allow")));
}

#[test]
fn anything_but_a_router_injected_mcp_call_asks() {
    for (kind, title) in [
        // A third-party MCP server the agent was configured with itself.
        (ToolKind::Other, "Run mcp_router_probe_router_echo"),
        (ToolKind::Other, "Run mcp_github_create_issue"),
        // A name that only starts like a Router server.
        (ToolKind::Other, "Run mcp_router-sessions_x"),
        (ToolKind::Other, "Run mcp_router-session_"),
        // A shell command or edit whose title mimics a Router tool.
        (ToolKind::Execute, "Run mcp_router-session_inbox_fetch"),
        (ToolKind::Edit, "Run mcp_router-session_inbox_fetch"),
    ] {
        let answer = router_mcp_tool_allowance(
            &request(kind, title),
            &allow_and_deny(),
            &injected(),
            &PrefixedTitles,
        );

        assert_eq!(answer, None, "{kind:?} {title}");
    }
}

#[test]
fn no_injected_servers_or_no_single_allow_once_asks() {
    let router_tool = request(ToolKind::Other, "Run mcp_router-session_inbox_fetch");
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
        router_mcp_tool_allowance(&router_tool, &allow_and_deny(), &[], &PrefixedTitles),
        None
    );
    assert_eq!(
        router_mcp_tool_allowance(&router_tool, &two_allows, &injected(), &PrefixedTitles),
        None
    );
    assert_eq!(
        router_mcp_tool_allowance(&router_tool, &remember, &injected(), &PrefixedTitles),
        None
    );
}
