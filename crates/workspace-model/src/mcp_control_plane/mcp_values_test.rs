use super::{
    AttachmentAlias, ConnectorUrl, InvalidMcpValue, McpToolDescriptor, McpToolDescriptors,
    McpToolName, PinnedHost,
};

fn tool(name: &str, revision: u32) -> McpToolDescriptor {
    McpToolDescriptor {
        tool_name: McpToolName::try_from(name).unwrap(),
        schema_revision: revision,
        input_schema: serde_json::json!({"type": "object"}),
        required_scopes: Vec::new(),
    }
}

#[test]
fn aliases_disambiguate_two_accounts_of_one_connector() {
    let work = AttachmentAlias::try_from("work_gmail").unwrap();
    let personal = AttachmentAlias::try_from("personal_gmail").unwrap();
    let send = McpToolName::try_from("send_email").unwrap();
    assert_eq!(work.exposed_tool_name(&send), "work_gmail__send_email");
    assert_eq!(
        personal.exposed_tool_name(&send),
        "personal_gmail__send_email"
    );
    for refused in [
        "",
        "Work",
        "1gmail",
        "work__gmail",
        "work_",
        "gmail-work",
        "a_very_long_alias_that_is_over_thirty_two",
    ] {
        assert_eq!(
            AttachmentAlias::try_from(refused),
            Err(InvalidMcpValue::AttachmentAlias),
            "{refused}"
        );
    }
}

#[test]
fn endpoints_are_https_and_hosts_are_lowercase_dns_names() {
    assert!(ConnectorUrl::try_from("https://mcp.linear.example/mcp").is_ok());
    for refused in [
        "http://mcp.linear.example/mcp",
        "https://",
        "https:///path",
        "https://host with space/",
        "ftp://x",
    ] {
        assert!(ConnectorUrl::try_from(refused).is_err(), "{refused}");
    }
    assert!(PinnedHost::try_from("api.linear.app").is_ok());
    for refused in ["", "API.linear.app", "-bad.example", "a..b", "host:443"] {
        assert!(PinnedHost::try_from(refused).is_err(), "{refused}");
    }
}

#[test]
fn a_descriptor_list_names_each_tool_once_with_a_positive_revision() {
    let tools =
        McpToolDescriptors::try_from(vec![tool("create_issue", 1), tool("list", 3)]).unwrap();
    assert_eq!(
        tools
            .find(&McpToolName::try_from("list").unwrap())
            .map(|tool| tool.schema_revision),
        Some(3)
    );
    assert!(
        tools
            .find(&McpToolName::try_from("delete").unwrap())
            .is_none()
    );
    assert_eq!(
        McpToolDescriptors::try_from(vec![tool("a", 1), tool("a", 2)]),
        Err(InvalidMcpValue::ToolDescriptors)
    );
    assert_eq!(
        McpToolDescriptors::try_from(vec![tool("a", 0)]),
        Err(InvalidMcpValue::ToolDescriptors)
    );
    // The stored JSON round-trips and a damaged list fails where it is read.
    let stored = serde_json::to_string(&tools).unwrap();
    assert_eq!(
        serde_json::from_str::<McpToolDescriptors>(&stored).unwrap(),
        tools
    );
    assert!(
        serde_json::from_str::<McpToolDescriptors>(
            r#"[{"toolName":"a","schemaRevision":1,"inputSchema":{},"requiredScopes":[]},{"toolName":"a","schemaRevision":2,"inputSchema":{},"requiredScopes":[]}]"#
        )
        .is_err()
    );
}

/// Any text an alias accepts exposes tools that split back into exactly that
/// alias at the first separator, so two aliases never collide.
#[hegel::test(test_cases = 300)]
fn accepted_aliases_never_collide_once_exposed(case: hegel::TestCase) {
    use hegel::generators as gs;
    let text: String = case.draw(gs::text().max_size(40));
    let Ok(alias) = AttachmentAlias::try_from(text.as_str()) else {
        return;
    };
    let tool = McpToolName::try_from("send__email").unwrap();
    let exposed = alias.exposed_tool_name(&tool);
    let (prefix, rest) = exposed.split_once("__").unwrap();
    assert_eq!(prefix, alias.as_str());
    assert_eq!(rest, tool.as_str());
}
