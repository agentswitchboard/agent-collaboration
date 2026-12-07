//! Assertions shared by the Person workspace governance wire tests.

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use std::fmt::Debug;

/// The value writes exactly `wire`, `wire` reads back to the value, and the
/// wire is closed: every object in it, at any depth, refuses an unknown field,
/// and every multi-word key refuses its snake_case spelling.
pub(super) fn assert_closed_round_trip<Message>(value: &Message, wire: &Value)
where
    Message: Serialize + DeserializeOwned + PartialEq + Debug,
{
    assert_eq!(&serde_json::to_value(value).unwrap(), wire);
    assert_eq!(
        &serde_json::from_value::<Message>(wire.clone()).unwrap(),
        value
    );
    for pointer in object_pointers(wire, String::new()) {
        let mut widened = wire.clone();
        object_at(&mut widened, &pointer).insert("unexpectedField".into(), json!(true));
        assert!(
            serde_json::from_value::<Message>(widened).is_err(),
            "unknown field accepted at {pointer:?} in {wire}"
        );
        let keys = wire
            .pointer(&pointer)
            .and_then(Value::as_object)
            .expect("pointer names an object")
            .keys();
        for key in keys.filter(|key| key.chars().any(char::is_uppercase)) {
            let mut renamed = wire.clone();
            let object = object_at(&mut renamed, &pointer);
            let field = object.remove(key).unwrap();
            object.insert(snake_case(key), field);
            assert!(
                serde_json::from_value::<Message>(renamed).is_err(),
                "snake_case {key:?} accepted at {pointer:?} in {wire}"
            );
        }
    }
}

/// The value refuses to decode from `wire`.
pub(super) fn assert_refused<Message: DeserializeOwned + Debug>(wire: &Value) {
    let decoded = serde_json::from_value::<Message>(wire.clone());
    assert!(decoded.is_err(), "accepted {wire}: {decoded:?}");
}

fn object_pointers(value: &Value, at: String) -> Vec<String> {
    match value {
        Value::Object(fields) => std::iter::once(at.clone())
            .chain(
                fields
                    .iter()
                    .flat_map(|(key, field)| object_pointers(field, format!("{at}/{key}"))),
            )
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .flat_map(|(index, item)| object_pointers(item, format!("{at}/{index}")))
            .collect(),
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => Vec::new(),
    }
}

fn object_at<'value>(value: &'value mut Value, pointer: &str) -> &'value mut Map<String, Value> {
    value
        .pointer_mut(pointer)
        .and_then(Value::as_object_mut)
        .expect("pointer names an object")
}

fn snake_case(key: &str) -> String {
    key.chars()
        .flat_map(|character| {
            if character.is_uppercase() {
                vec!['_', character.to_ascii_lowercase()]
            } else {
                vec![character]
            }
        })
        .collect()
}

pub(super) const WORKSPACE: &str = "01890f2e-7b4c-7cc0-98c4-0000000000a1";
pub(super) const OTHER_WORKSPACE: &str = "01890f2e-7b4c-7cc0-98c4-0000000000a2";
pub(super) const PERSON: &str = "01890f2e-7b4c-7cc0-98c4-0000000000b1";
pub(super) const MANAGER: &str = "01890f2e-7b4c-7cc0-98c4-0000000000b2";
pub(super) const OPERATION: &str = "01890f2e-7b4c-7cc0-98c4-0000000000c1";
pub(super) const MEMBERSHIP: &str = "01890f2e-7b4c-7cc0-98c4-0000000000d1";
pub(super) const JOIN_REQUEST: &str = "01890f2e-7b4c-7cc0-98c4-0000000000e1";
pub(super) const CREATED_AT: &str = "2026-12-06T10:00:00Z";
pub(super) const UPDATED_AT: &str = "2026-12-06T11:30:00.250Z";
pub(super) const EXPIRES_AT: &str = "2026-12-20T10:00:00Z";

/// Parse a fixture value through its own wire decoder.
pub(super) fn parse<Value: DeserializeOwned>(text: &str) -> Value {
    serde_json::from_value(json!(text)).unwrap()
}
