use super::*;
use serde_json::json;

#[test]
fn only_explicit_extras_change_the_standard_protocol() {
    let plain = CustomAcpBehavior(CustomAcpExtras::default());
    assert_eq!(plain.steer_wire(), SteerWire::RouterExtension);
    assert_eq!(plain.compact(), Err(ProviderError::Unsupported));
    assert_eq!(
        plain.mcp_tool_schema_patterns(),
        McpToolSchemaPatterns::Ecma262
    );
    let custom = CustomAcpBehavior(
        serde_json::from_value(
            json!({"steer":"secondPrompt","compactCommand":"/shrink","toolSchemaPatterns":"re2"}),
        )
        .unwrap(),
    );
    assert_eq!(custom.steer_wire(), SteerWire::ConcurrentPrompt);
    assert_eq!(
        custom.compact().unwrap(),
        PreparedCompact::Prompt(vec![PromptContent::text("/shrink".into()).unwrap()])
    );
    assert_eq!(
        custom.mcp_tool_schema_patterns(),
        McpToolSchemaPatterns::Re2
    );
    for invalid in [
        json!({"steer":"other"}),
        json!({"toolSchemaPatterns":"unknown"}),
        json!({"compactCommand":"prompt"}),
        json!({"compactCommand":"/"}),
        json!({"compactCommand":"/x y"}),
        json!({"unknown":true}),
    ] {
        assert!(serde_json::from_value::<CustomAcpExtras>(invalid).is_err());
    }
}
