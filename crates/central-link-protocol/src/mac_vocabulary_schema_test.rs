//! Check C.1: Mac `ToRouter` production schema snapshots, negative controls,
//! and shared header-value reader table.

#[path = "mac_vocabulary_projection_test.rs"]
mod projection;

use std::path::PathBuf;

use serde_json::{Map, Value, json};

use self::projection::MacToRouterFrame;
use crate::{MAC_VOCABULARY_HEADER, MacVocabulary};

fn canonicalize(value: Value) -> Value {
    match value {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map
                .into_iter()
                .filter(|(key, value)| !(key == "description" && value.is_string()))
                .map(|(key, value)| (key, canonicalize(value)))
                .collect();
            entries.sort_by(|left, right| left.0.cmp(&right.0));
            let mut sorted = Map::new();
            for (key, value) in entries {
                sorted.insert(key, value);
            }
            Value::Object(sorted)
        }
        Value::Array(items) => Value::Array(items.into_iter().map(canonicalize).collect()),
        scalar @ (Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_)) => scalar,
    }
}

pub(super) fn snapshot_path(number: u16) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("snapshots")
        .join(format!("mac-vocabulary-{number}.json"))
}

pub(super) fn load_schema(number: u16) -> Value {
    let path = snapshot_path(number);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
    serde_json::from_str(&text)
        .unwrap_or_else(|error| panic!("invalid JSON in {}: {error}", path.display()))
}

pub(super) fn load_validator(number: u16) -> jsonschema::Validator {
    let path = snapshot_path(number);
    let schema = load_schema(number);
    jsonschema::validator_for(&schema)
        .unwrap_or_else(|error| panic!("invalid JSON Schema in {}: {error}", path.display()))
}

#[test]
fn mac_vocabulary_snapshot_matches_current_code() {
    let current = MacVocabulary::CURRENT.number();
    let raw = serde_json::to_value(schemars::schema_for!(MacToRouterFrame)).unwrap();
    let canonical = canonicalize(raw);
    let mut rendered = serde_json::to_string_pretty(&canonical).unwrap();
    rendered.push('\n');

    let path = snapshot_path(current);
    if std::env::var_os("BLESS_MAC_VOCABULARY_SCHEMA").is_some() {
        std::fs::write(&path, &rendered).unwrap();
    }

    let expected = std::fs::read_to_string(&path).unwrap_or_else(|error| {
        panic!(
            "missing snapshot {} ({error}). Raise MacVocabulary::CURRENT, store the new snapshot \
             (BLESS_MAC_VOCABULARY_SCHEMA=1), and name the older word in mac_vocabulary_downgrade.rs.",
            path.display()
        )
    });
    assert_eq!(
        rendered, expected,
        "Mac ToRouter wire schema changed without updating MacVocabulary::CURRENT ({current}). \
         If you added a word or field that Central can send to a Mac: \
         1) increment MacVocabulary::CURRENT in crates/central-link-protocol/src/mac_vocabulary.rs, \
         2) store snapshots/mac-vocabulary-<CURRENT>.json (BLESS_MAC_VOCABULARY_SCHEMA=1), \
         3) add the older word for every prior vocabulary number in mac_vocabulary_downgrade.rs."
    );

    for number in 0..=current {
        let path = snapshot_path(number);
        let raw_text = std::fs::read_to_string(&path).unwrap();
        let parsed: Value = serde_json::from_str(&raw_text).unwrap();
        let mut canonical_text = serde_json::to_string_pretty(&canonicalize(parsed)).unwrap();
        canonical_text.push('\n');
        assert_eq!(
            raw_text,
            canonical_text,
            "stored snapshot {} must stay canonical (sorted keys, no string description annotations)",
            path.display()
        );
    }
}

#[test]
fn stored_vocabulary_schemas_reject_unknown_word_field_and_frame_field() {
    let id = "019f0000-0000-7000-8000-000000000001";
    let valid_welcome = json!({
        "kind": "welcome",
        "machineId": id,
        "centralTime": "2030-01-01T00:00:00Z",
        "effectiveExpiresAt": "2030-01-01T00:10:00Z"
    });
    let valid_mail_refusal = json!({
        "kind": "reply",
        "correlationId": id,
        "result": {
            "kind": "mail",
            "reply": {
                "kind": "refused",
                "value": {
                    "kind": "unknownSession",
                    "value": {
                        "target": {"machineId": id, "sessionId": "target"}
                    }
                }
            }
        }
    });

    // Negative control 1: unknown word (enum variant).
    let unknown_word = json!({
        "kind": "reply",
        "correlationId": id,
        "result": {
            "kind": "mail",
            "reply": {
                "kind": "refused",
                "value": {
                    "kind": "futureUnknownWord",
                    "value": {
                        "target": {"machineId": id, "sessionId": "target"}
                    }
                }
            }
        }
    });

    // Negative control 2: unknown field inside an inner struct/variant.
    let unknown_inner_field = json!({
        "kind": "reply",
        "correlationId": id,
        "result": {
            "kind": "mail",
            "reply": {
                "kind": "refused",
                "value": {
                    "kind": "unknownSession",
                    "value": {
                        "target": {"machineId": id, "sessionId": "target"},
                        "extraField": true
                    }
                }
            }
        }
    });

    // Negative control 3: additional field on a top-level DataFrame.
    let extra_frame_field = json!({
        "kind": "welcome",
        "machineId": id,
        "centralTime": "2030-01-01T00:00:00Z",
        "effectiveExpiresAt": "2030-01-01T00:10:00Z",
        "extraFrameField": "unexpected"
    });

    for number in 0..=MacVocabulary::CURRENT.number() {
        let validator = load_validator(number);
        assert!(
            validator.is_valid(&valid_welcome),
            "v{number} must accept Welcome"
        );
        assert!(
            validator.is_valid(&valid_mail_refusal),
            "v{number} must accept UnknownSession refusal"
        );
        assert!(
            !validator.is_valid(&unknown_word),
            "v{number} schema failed counter-check: accepted an unknown word"
        );
        assert!(
            !validator.is_valid(&unknown_inner_field),
            "v{number} schema failed counter-check: accepted an unknown inner field"
        );
        assert!(
            !validator.is_valid(&extra_frame_field),
            "v{number} schema failed counter-check: accepted an additional frame field"
        );
    }

    // Confirm v0 rejects a v1 word while v1 accepts it.
    let closed_refusal = json!({
        "kind": "reply",
        "correlationId": id,
        "result": {
            "kind": "mail",
            "reply": {
                "kind": "refused",
                "value": {
                    "kind": "recipientSessionClosed",
                    "value": {
                        "target": {"machineId": id, "sessionId": "target"}
                    }
                }
            }
        }
    });
    assert!(!load_validator(0).is_valid(&closed_refusal));
    assert!(load_validator(1).is_valid(&closed_refusal));
    assert!(load_validator(2).is_valid(&closed_refusal));

    // Confirm no older vocabulary reads the still-waiting word while v4 does.
    let still_waiting = json!({
        "kind": "deliver",
        "sender": { "kind": "central" },
        "message": {
            "messageId": id, "sender": { "kind": "central" },
            "target": {"machineId": id, "sessionId": "target"},
            "body": {
                "kind": "deliveryOutcome", "messageId": id, "requestId": id,
                "outcome": {
                    "kind": "stillWaiting", "arrivedAt": null,
                    "cutoff": "2030-01-08T00:00:00Z"
                }
            },
            "state": { "kind": "queued" }, "source": null,
            "createdAt": "2030-01-01T00:15:00Z", "updatedAt": "2030-01-01T00:15:00Z"
        }
    });
    for number in 0..=3 {
        assert!(
            !load_validator(number).is_valid(&still_waiting),
            "v{number}"
        );
    }
    assert!(load_validator(4).is_valid(&still_waiting));

    // Confirm v0 and v1 reject providerToolRequest while v2 accepts it.
    let tool_request_read = json!({
        "kind": "centralCallReply",
        "correlationId": id,
        "result": {
            "kind": "answered",
            "reply": {
                "call": "readApprovalForSession",
                "envelope": {
                    "target": {"organizationId": id},
                    "body": {
                        "kind": "request",
                        "view": {
                            "kind": "providerToolRequest",
                            "requestId": id,
                            "sessionId": id,
                            "offer": {
                                "title": "Run ls",
                                "tool": "run_command",
                                "kind": "execute",
                                "input": {"kind": "reported", "json": "{\"command\":\"ls\"}"},
                                "changes": [],
                                "texts": [],
                                "locations": [],
                                "attachments": [],
                                "options": [{
                                    "id": 1,
                                    "label": "Allow",
                                    "effect": "allow",
                                    "lasts": {"kind": "thisRequest"}
                                }]
                            },
                            "state": {"kind": "waiting", "status": "pending"},
                            "window": {
                                "raisedAt": "2030-01-01T00:00:00Z",
                                "deadline": "2030-01-01T01:00:00Z"
                            }
                        }
                    }
                }
            }
        }
    });
    assert!(!load_validator(0).is_valid(&tool_request_read));
    assert!(!load_validator(1).is_valid(&tool_request_read));
    assert!(load_validator(2).is_valid(&tool_request_read));
}

#[test]
fn mac_vocabulary_header_reader_matches_shared_table() {
    assert_eq!(MAC_VOCABULARY_HEADER, "x-switchboard-mac-vocabulary");
    assert_eq!(MacVocabulary::CURRENT.header_value(), "10");
    let cases: &[(&[&str], MacVocabulary)] = &[
        (&[], MacVocabulary::V0),
        (&["0"], MacVocabulary::V0),
        (&["1"], MacVocabulary::V1),
        (&["2"], MacVocabulary::V2),
        (&["3"], MacVocabulary::V3),
        (&["4"], MacVocabulary::new(4)),
        (&["5"], MacVocabulary::new(5)),
        (&["6"], MacVocabulary::new(6)),
        (&["7"], MacVocabulary::new(7)),
        (&["8"], MacVocabulary::new(8)),
        (&["9"], MacVocabulary::new(9)),
        (&["10"], MacVocabulary::CURRENT),
        (&["65535"], MacVocabulary::CURRENT),
        (&["999999999999999999999999999999"], MacVocabulary::CURRENT),
        (&["000000000000000000000000000000"], MacVocabulary::V0),
        (&["+1"], MacVocabulary::V0),
        (&[" 1"], MacVocabulary::V0),
        (&["1 "], MacVocabulary::V0),
        (&["1 0"], MacVocabulary::V0),
        (&["rubbish"], MacVocabulary::V0),
        (&[""], MacVocabulary::V0),
        (&["-1"], MacVocabulary::V0),
        (&["1.0"], MacVocabulary::V0),
        (&["\0"], MacVocabulary::V0),
        (&["1", "1"], MacVocabulary::V0),
        (&["1, 1"], MacVocabulary::V0),
    ];
    for (input, expected) in cases {
        assert_eq!(
            MacVocabulary::from_header_values(input),
            *expected,
            "header values {input:?}"
        );
    }
}
