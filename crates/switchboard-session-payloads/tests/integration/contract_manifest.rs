use serde_json::{Value, json};

pub(super) const TIMESTAMP_LEXICAL_EXCEPTION: &str = "first-seen-integer-token";
pub(super) const FORMAT_VERSION_LEXICAL_EXCEPTION: &str = "event-format-version-integer-token";
pub(super) const BOUNDED_TEXT_SIZE_EXCEPTION: &str = "bounded-text-full-bytes-ge-utf8-len";

/// The one revision named by the manifest and by every example file it covers.
/// Advance the number whenever a published type or example changes.
pub(super) const REVISION: &str = "session-read-contract-v1-r3";

pub(super) const ROOTS: [&str; 4] = ["Item", "SessionEventRecord", "LoadRequest", "LoadQuery"];

// The five read calls' answers belong to mac-cutover DEL-11, which moves them into roots.
pub(super) const DEFERRED_ROOTS: [&str; 9] = [
    "InspectResult",
    "PageRequest",
    "PageResult",
    "FollowStart",
    "FollowRecord",
    "FollowEnd",
    "SearchRequest",
    "SearchResult",
    "WaitingApprovalsResult",
];

pub(super) fn manifest() -> Value {
    json!({
        "name": "session-read-contract",
        "version": 1,
        "revision": REVISION,
        "roots": ROOTS,
        "deferredRoots": DEFERRED_ROOTS,
        "plainValidatorLimitations": [
            {
                "rule": "checked-utf8-byte-limits",
                "detail": "A plain validator ignores x-maxUtf8Bytes. The contract test registers it and the consumer generates a UTF-8 byte-length check."
            },
            {
                "rule": TIMESTAMP_LEXICAL_EXCEPTION,
                "detail": "JSON Schema accepts an integral JSON number such as 1.0. The Rust timestamp reader requires an integer token."
            },
            {
                "rule": FORMAT_VERSION_LEXICAL_EXCEPTION,
                "detail": "JSON Schema accepts an integral JSON number such as 1.0 or 1e0 for SessionEventRecord.formatVersion. The Rust reader and the generated consumer require an integer token from 0 to 4294967295."
            },
            {
                "rule": BOUNDED_TEXT_SIZE_EXCEPTION,
                "detail": "JSON Schema checks that cut text has fullBytes and whole text has none, but cannot compare the decimal text of fullBytes with the UTF-8 byte length of text. The Rust reader and the generated consumer refuse fullBytes below the kept bytes."
            }
        ],
        "inherited": {
            "policy": "Inherited from workspace-ids. Each root includes the rules for the types it uses.",
            "types": [
                {
                    "name": "SessionOperationId",
                    "roots": ["LoadRequest", "LoadQuery"],
                    "schema": "String with a lower-case, hyphenated RFC 4122 UUIDv7 pattern.",
                    "rustReader": "Requires a lower-case, hyphenated canonical RFC 4122 UUIDv7.",
                    "additionalRefusals": []
                },
                {
                    "name": "SessionId",
                    "roots": ["Item", "SessionEventRecord", "LoadRequest", "LoadQuery"],
                    "schema": "String with 1 to 4096 characters, a pattern that excludes NUL, and x-maxUtf8Bytes set to 4096.",
                    "rustReader": "Requires 1 to 4096 UTF-8 bytes and refuses NUL.",
                    "additionalRefusals": []
                },
                {
                    "name": "MachineId",
                    "roots": ["Item", "SessionEventRecord", "LoadRequest", "LoadQuery"],
                    "schema": "String with a lower-case, hyphenated RFC 4122 UUIDv7 pattern.",
                    "rustReader": "Requires the same UUID representation.",
                    "additionalRefusals": []
                },
                {
                    "name": "SessionRef",
                    "roots": ["Item", "SessionEventRecord", "LoadRequest", "LoadQuery"],
                    "schema": "Closed object requiring machineId and sessionId with their inherited schema rules.",
                    "rustReader": "Requires the named pair and applies the inherited identifier readers.",
                    "additionalRefusals": []
                }
            ]
        },
        "jsonParserBoundary": "Duplicate keys and numeric token spellings inside raw values are handled by the JSON parser."
    })
}

#[test]
fn session_read_manifest_keeps_the_exact_scope_and_inherited_limits() {
    let manifest = manifest();
    assert_eq!(manifest.get("name"), Some(&json!("session-read-contract")));
    assert_eq!(manifest.get("version"), Some(&json!(1)));
    assert_eq!(
        manifest.get("revision"),
        Some(&json!("session-read-contract-v1-r3"))
    );
    assert_eq!(
        manifest.get("roots"),
        Some(&json!([
            "Item",
            "SessionEventRecord",
            "LoadRequest",
            "LoadQuery"
        ]))
    );
    assert_eq!(
        manifest.get("deferredRoots"),
        Some(&json!([
            "InspectResult",
            "PageRequest",
            "PageResult",
            "FollowStart",
            "FollowRecord",
            "FollowEnd",
            "SearchRequest",
            "SearchResult",
            "WaitingApprovalsResult"
        ])),
    );
    let inherited = manifest
        .pointer("/inherited/types")
        .and_then(Value::as_array)
        .unwrap();
    let names = inherited
        .iter()
        .map(|entry| entry.get("name").and_then(Value::as_str).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        names,
        ["SessionOperationId", "SessionId", "MachineId", "SessionRef"]
    );
    let limits = manifest
        .get("plainValidatorLimitations")
        .and_then(Value::as_array)
        .unwrap();
    let rules = limits
        .iter()
        .map(|limit| limit.get("rule").and_then(Value::as_str).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        rules,
        [
            "checked-utf8-byte-limits",
            "first-seen-integer-token",
            "event-format-version-integer-token",
            "bounded-text-full-bytes-ge-utf8-len"
        ]
    );
}

#[test]
fn session_load_schemas_retain_the_inherited_workspace_id_contracts() {
    use switchboard_session_payloads::{LoadQuery, LoadRequest};

    assert_inherited_load_rules::<LoadRequest>();
    assert_inherited_load_rules::<LoadQuery>();
}

fn assert_inherited_load_rules<
    T: schemars::JsonSchema + serde::de::DeserializeOwned + serde::Serialize,
>() {
    use super::{
        LOAD, OPERATION_ID,
        contract_artifacts::replace_field,
        contract_schema::{contract_validator, schema_for},
    };

    let schema = schema_for::<T>();
    let validator = contract_validator(&schema);
    let root = std::any::type_name::<T>();
    let load: Value = serde_json::from_str(LOAD).unwrap();
    assert!(validator.is_valid(&load));
    assert!(serde_json::from_value::<T>(load.clone()).is_ok());
    for definition in ["SessionOperationId", "SessionId", "MachineId"] {
        assert_eq!(
            schema
                .pointer(&format!("/$defs/{definition}/type"))
                .and_then(Value::as_str),
            Some("string"),
        );
    }
    assert!(
        schema
            .pointer("/$defs/MachineId/pattern")
            .and_then(Value::as_str)
            .is_some()
    );
    assert_eq!(
        schema.pointer("/$defs/SessionRef/additionalProperties"),
        Some(&Value::Bool(false)),
    );

    for (pointer, case, value, accepted) in [
        (
            "/target/machineId",
            "trailing line feed",
            json!(format!("{OPERATION_ID}\n")),
            false,
        ),
        (
            "/target/machineId",
            "version 4",
            json!("01890f2e-7b4c-4cc0-98c4-000000000001"),
            false,
        ),
        (
            "/operationId",
            "canonical UUIDv7",
            json!(OPERATION_ID),
            true,
        ),
        ("/operationId", "malformed UUID", json!("not-a-uuid"), false),
        (
            "/operationId",
            "uppercase",
            json!(OPERATION_ID.to_uppercase()),
            false,
        ),
        (
            "/operationId",
            "version 4",
            json!("01890f2e-7b4c-4cc0-98c4-000000000001"),
            false,
        ),
        (
            "/operationId",
            "non-RFC variant",
            json!("01890f2e-7b4c-7cc0-08c4-000000000001"),
            false,
        ),
        (
            "/operationId",
            "no hyphens",
            json!(OPERATION_ID.replace('-', "")),
            false,
        ),
        (
            "/operationId",
            "braces",
            json!(format!("{{{OPERATION_ID}}}")),
            false,
        ),
        (
            "/operationId",
            "trailing line feed",
            json!(format!("{OPERATION_ID}\n")),
            false,
        ),
        ("/operationId", "empty", json!(""), false),
        ("/target/sessionId", "one byte", json!("x"), true),
        (
            "/target/sessionId",
            "4096 UTF-8 bytes",
            json!("é".repeat(2048)),
            true,
        ),
        (
            "/target/sessionId",
            "4097 UTF-8 bytes below the character limit",
            json!(format!("{}x", "é".repeat(2048))),
            false,
        ),
        ("/target/sessionId", "empty", json!(""), false),
        ("/target/sessionId", "NUL", json!("fixture\0value"), false),
        (
            "/target/sessionId",
            "internal newline",
            json!("line\nnext"),
            true,
        ),
        (
            "/target/sessionId",
            "internal tab",
            json!("first\tfield"),
            true,
        ),
    ] {
        let mut input = load.clone();
        replace_field(&mut input, pointer, value);
        let decoded = serde_json::from_value::<T>(input.clone());
        assert_eq!(
            decoded.is_ok(),
            accepted,
            "{root} {pointer} {case}: Rust reader"
        );
        assert_eq!(
            validator.is_valid(&input),
            accepted,
            "{root} {pointer} {case}: JSON Schema"
        );
        if let Ok(decoded) = decoded {
            let encoded = serde_json::to_value(decoded).unwrap();
            assert_eq!(
                encoded.pointer(pointer),
                input.pointer(pointer),
                "{root} {pointer} {case}: exact round trip"
            );
        }
    }
}
