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

/// The alias grammar, written independently of the constructor: a lowercase
/// letter, then lowercase letters and digits with single underscores only
/// between them, at most 32 characters.
fn alias_grammar_accepts(text: &str) -> bool {
    let characters: Vec<char> = text.chars().collect();
    let word = |character: &char| character.is_ascii_lowercase() || character.is_ascii_digit();
    let Some(first) = characters.first() else {
        return false;
    };
    characters.len() <= 32
        && first.is_ascii_lowercase()
        && characters.iter().enumerate().all(|(index, character)| {
            word(character) || (*character == '_' && characters.get(index + 1).is_some_and(word))
        })
}

/// Text drawn three ways: arbitrary, built from the grammar, and built from
/// the grammar then nudged by one near-miss character.
fn alias_candidate(case: &hegel::TestCase) -> String {
    use hegel::generators as gs;
    let letters: Vec<char> = ('a'..='z').collect();
    let word: Vec<char> = ('a'..='z').chain('0'..='9').collect();
    match case.draw(gs::sampled_from(vec![0_u8, 1, 2])) {
        0 => case.draw(gs::text().max_size(40)),
        shape => {
            let mut text = String::from(case.draw(gs::sampled_from(letters)));
            let segments: Vec<Vec<char>> = case
                .draw(gs::vecs(gs::vecs(gs::sampled_from(word.clone())).max_size(8)).max_size(5));
            for segment in segments.into_iter().filter(|segment| !segment.is_empty()) {
                text.push('_');
                text.extend(segment);
            }
            if shape == 2 {
                let nudge = case.draw(gs::sampled_from(vec!["_", "__", "-", "A", " ", "9"]));
                if case.draw(gs::booleans()) {
                    text.push_str(nudge);
                } else {
                    text.insert_str(0, nudge);
                }
            }
            text
        }
    }
}

/// Exactly the grammar's aliases are accepted, and any accepted alias
/// exposes tools that split back into exactly that alias at the first
/// separator, so two aliases never collide. Both accepted and refused text
/// is reached.
#[test]
fn accepted_aliases_follow_the_grammar_and_never_collide_once_exposed() {
    let (mut accepted, mut refused) = (0_u32, 0_u32);
    hegel::Hegel::new(|case| {
        let text = alias_candidate(&case);
        let parsed = AttachmentAlias::try_from(text.as_str());
        assert_eq!(parsed.is_ok(), alias_grammar_accepts(&text), "{text:?}");
        let Ok(alias) = parsed else {
            refused += 1;
            return;
        };
        accepted += 1;
        let tool = McpToolName::try_from("send__email").unwrap();
        let exposed = alias.exposed_tool_name(&tool);
        let (prefix, rest) = exposed.split_once("__").unwrap();
        assert_eq!(prefix, alias.as_str());
        assert_eq!(rest, tool.as_str());
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    eprintln!("alias reach: accepted {accepted}, refused {refused}");
    assert!(accepted > 0, "no generated alias was accepted");
    assert!(refused > 0, "no generated text was refused");
}
