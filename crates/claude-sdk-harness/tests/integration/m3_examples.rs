//! Validate the public examples against the wire schema and the typed consumer.
use jsonschema::{Keyword, ValidationError};
use serde_json::Value;
use std::collections::HashSet;
use switchboard_session_payloads::{
    AssistantBody, Item, ItemBody, SessionBody, ToolAction, ToolState, UsageAmount, UsageMetric,
    UsageScope, UserBody,
};

// The published schema uses UTF-8 byte limits in addition to JSON Schema's character limits.
struct Utf8ByteLimit(u64);

impl<'a> Keyword<'a> for Utf8ByteLimit {
    fn validate(&self, instance: &'a Value) -> Result<(), ValidationError<'a>> {
        if self.is_valid(instance) {
            Ok(())
        } else {
            Err(ValidationError::custom("text exceeds its UTF-8 byte limit"))
        }
    }

    fn is_valid(&self, instance: &'a Value) -> bool {
        instance.as_str().is_none_or(|s| s.len() as u64 <= self.0)
    }
}

#[test]
fn recorded_items_include_the_tool_result_and_the_projectors_usage_metrics() {
    let schema = serde_json::from_str(include_str!(
        "../../../switchboard-session-payloads/contracts/Item.schema.json"
    ))
    .unwrap();
    let validator = jsonschema::options()
        .with_keyword("x-maxUtf8Bytes", |_, value, _| {
            let limit = value
                .as_u64()
                .ok_or_else(|| ValidationError::custom("invalid byte limit"))?;
            Ok(Box::new(Utf8ByteLimit(limit)))
        })
        .build(&schema)
        .unwrap();

    let mut ids = HashSet::new();
    let mut previous = None;
    let mut user = false;
    let mut assistant = false;
    let mut shell_result = false;
    let mut input_tokens = false;
    let mut cost = false;
    for (index, line) in include_str!("../fixtures/claude_sdk_m3_examples.jsonl")
        .lines()
        .enumerate()
    {
        let raw: Value = serde_json::from_str(line).unwrap();
        assert!(
            validator.is_valid(&raw),
            "invalid Item at line {}",
            index + 1
        );
        let item: Item = serde_json::from_str(line).unwrap();
        assert_eq!(serde_json::to_value(&item).unwrap(), raw);
        assert!(ids.insert(item.id), "duplicate item in final snapshot");
        assert!(
            previous
                .replace(item.order)
                .is_none_or(|order| order < item.order)
        );
        match item.body {
            ItemBody::User {
                body: UserBody::Message { text, .. },
            } => user |= !text.text().is_empty(),
            ItemBody::Assistant {
                body: AssistantBody::Message { text },
                ..
            } => {
                assistant |= !text.text().is_empty();
            }
            ItemBody::Assistant {
                body: AssistantBody::ToolCall { call },
                ..
            } => {
                if let (
                    ToolAction::Shell { command, .. },
                    ToolState::Completed {
                        output: Some(output),
                        ..
                    },
                ) = (&call.action, &call.state)
                {
                    shell_result |= !command.text().is_empty() && !output.text().is_empty();
                }
            }
            ItemBody::Session {
                body: SessionBody::Usage { reading },
            } => match reading.metric {
                UsageMetric::InputTokens => {
                    assert_eq!(reading.scope, UsageScope::Turn);
                    assert!(matches!(reading.amount, UsageAmount::Count { .. }));
                    input_tokens = true;
                }
                UsageMetric::Cost => {
                    assert_eq!(reading.scope, UsageScope::Session);
                    assert!(
                        matches!(reading.amount, UsageAmount::Money {currency, ..} if currency.as_str() == "USD")
                    );
                    cost = true;
                }
                _ => {}
            },
            _ => {}
        }
    }
    assert!(!ids.is_empty(), "no M3 examples");
    assert!(user && assistant, "missing prompt or assistant message");
    assert!(shell_result, "missing completed shell call with output");
    assert!(
        input_tokens && cost,
        "missing input token count or session cost"
    );
    assert!(
        ids.iter()
            .all(|id| uuid::Uuid::parse_str(id.as_str())
                .is_ok_and(|value| value.get_version_num() == 7)),
        "the session hub must assign each item a UUIDv7"
    );
}
