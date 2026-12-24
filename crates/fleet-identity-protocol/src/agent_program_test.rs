use super::*;

#[test]
fn only_canonical_endpoints_round_trip() {
    for raw in ["a", "9", "my-agent", "a--", &"x".repeat(32)] {
        let id = CustomAgentId::try_from(raw.to_owned()).unwrap();
        let endpoint = format!("acp-{raw}-local");
        assert_eq!(id.endpoint_id(), endpoint);
        assert_eq!(CustomAgentId::from_endpoint_id(&endpoint), Some(id));
    }
    for raw in ["", "-bad", "a/b", "CAP", "a_b", "é", &"x".repeat(33)] {
        assert!(CustomAgentId::try_from(raw.to_owned()).is_err());
        assert!(CustomAgentId::from_endpoint_id(&format!("acp-{raw}-local")).is_none());
    }
    for raw in ["codex-local", "acp-a", "a-local", "acp-a-local.sock"] {
        assert!(CustomAgentId::from_endpoint_id(raw).is_none());
    }
}

#[test]
fn saved_names_check_permanent_rules_only() {
    for name in ["Codex", "Claude Code", "Grok Build", &"界".repeat(64)] {
        assert_eq!(
            CustomAgentName::try_from(name.to_owned()).unwrap().as_str(),
            name
        );
    }
    for invalid in [
        "",
        " a",
        "a ",
        "a\tb",
        "a\u{a0}b",
        "a\u{200b}b",
        "a\u{202e}b",
        "a\u{e0100}b",
        &"a".repeat(65),
    ] {
        assert!(CustomAgentName::try_from(invalid.to_owned()).is_err());
    }
}
