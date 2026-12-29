use super::super::ToolSurface;
use collaboration_protocol::McpEndpoint;
use serde_json::{Value, json};

fn assert_open(node: &Value) {
    match node {
        Value::Object(fields) => {
            if let Some(rule) = fields.get("additionalProperties") {
                assert_ne!(rule, false);
                assert_ne!(rule, &json!({"not":{}}));
            }
            fields.values().for_each(assert_open);
        }
        Value::Array(items) => items.iter().for_each(assert_open),
        _ => {}
    }
}
#[test]
fn all_endpoints_accept_additive_output_and_keep_closed_inputs() {
    let mut checked = 0;
    for endpoint in [
        McpEndpoint::Session,
        McpEndpoint::Coordination,
        McpEndpoint::Workspace,
    ] {
        let surface = ToolSurface::new(endpoint, None);
        assert!(!surface.tools().is_empty());
        for tool in surface.tools() {
            let output = json!(tool.output_schema);
            assert_open(&output);
            if matches!(
                tool.name.as_ref(),
                "conversation_prompt" | "message_inbox" | "endpoints_list"
            ) {
                assert_eq!(
                    tool.input_schema.get("additionalProperties"),
                    Some(&Value::Bool(false)),
                    "{}",
                    tool.name
                );
                checked += 1;
            }
            if tool.name == "message_inbox" {
                let validator = jsonschema::validator_for(&output).unwrap();
                assert!(validator.is_valid(
                    &json!({"kind":"returned","value":{"messages":[],"futureAdditiveField":true}})
                ));
                assert!(
                    !validator.is_valid(&json!({"kind":"returned","value":{"messages":false}}))
                );
            }
        }
    }
    assert_eq!(checked, 3);
}

#[test]
fn typed_maps_and_literal_examples_survive() {
    let mut schema = json!({"additionalProperties":{"type":"object","additionalProperties":false},"examples":[{"additionalProperties":false}]});
    super::open_output_schema_for_additive_fields(&mut schema);
    assert_eq!(
        schema,
        json!({"additionalProperties":{"type":"object"},"examples":[{"additionalProperties":false}]})
    );
}
