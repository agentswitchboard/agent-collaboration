use serde_json::{Value, json};

pub(super) const TIMESTAMP_LEXICAL_EXCEPTION: &str = "first-seen-integer-token";
pub(super) const FORMAT_VERSION_LEXICAL_EXCEPTION: &str = "event-format-version-integer-token";
pub(super) const BOUNDED_TEXT_SIZE_EXCEPTION: &str = "bounded-text-full-bytes-ge-utf8-len";

pub(super) const READ_CALL_INTEGER_EXCEPTION: &str = "read-call-integer-tokens";

/// The one revision named by the manifest and by every example file it covers.
/// Advance the number whenever a published type or example changes.
pub(super) const REVISION: &str = "session-read-contract-v1-r11";

/// The roots whose types this crate owns and whose files this crate's exporter writes.
pub(super) const ROOTS: [&str; 4] = ["Item", "SessionEventRecord", "LoadRequest", "LoadQuery"];

/// The read-call roots `switchboard-session-calls` owns and writes into this directory.
pub(super) const CALL_ROOTS: [&str; 28] = [
    "InspectRequest",
    "InspectResponse",
    "PageRequest",
    "PageResponse",
    "FollowRequest",
    "FollowFrame",
    "FollowEnd",
    "SearchRequest",
    "SearchResponse",
    "WaitingApprovalsRequest",
    "WaitingApprovalsResponse",
    "LoadResponse",
    "CommandRequest",
    "CommandResponse",
    "CapabilitiesRequest",
    "CapabilitiesResponse",
    "StartOptionsRequest",
    "StartOptionsResponse",
    "SettingsChangeRequest",
    "SettingsChangeResponse",
    "BeginStageRequest",
    "StageResponse",
    "FilesFindRequest",
    "FilesFindResponse",
    "SideQuestionRequest",
    "SideQuestionCancelRequest",
    "SideQuestionStatusRequest",
    "SideQuestionResponse",
];

/// The read-call roots whose refusals are published beside their examples.
pub(super) const CALL_ROOTS_WITH_REFUSALS: [&str; 5] = [
    "FollowEnd",
    "InspectResponse",
    "PageRequest",
    "PageResponse",
    "SearchResponse",
];

/// Page rules the Rust reader enforces and a plain JSON Schema validator cannot.
pub(super) const PAGE_ITEM_PLACES_EXCEPTION: &str = "page-item-places-increase";
pub(super) const EMPTY_PAGE_EDGES_EXCEPTION: &str = "empty-page-edges-exhausted";

fn all_roots() -> Vec<&'static str> {
    ROOTS.into_iter().chain(CALL_ROOTS).collect()
}

fn every_root_except(excluded: &[&str]) -> Vec<&'static str> {
    all_roots()
        .into_iter()
        .filter(|root| !excluded.contains(root))
        .collect()
}

fn inherited(
    name: &str,
    roots: Vec<&'static str>,
    schema: &str,
    rust_reader: &str,
    additional_refusals: &[&str],
) -> Value {
    json!({
        "name": name,
        "roots": roots,
        "schema": schema,
        "rustReader": rust_reader,
        "additionalRefusals": additional_refusals,
    })
}

const UUID_V7_SCHEMA: &str = "String with a lower-case, hyphenated RFC 4122 UUIDv7 pattern.";
const UUID_V7_READER: &str = "Requires the same UUID representation.";

pub(super) fn manifest() -> Value {
    let without_address = [
        "CapabilitiesResponse",
        "StartOptionsRequest",
        "StartOptionsResponse",
        "SettingsChangeResponse",
        "FilesFindResponse",
        "SideQuestionResponse",
    ];
    let address_roots = every_root_except(
        &[
            &["Item", "SessionEventRecord", "SearchRequest"][..],
            &without_address,
        ]
        .concat(),
    );
    json!({
        "name": "session-read-contract",
        "version": 1,
        "revision": REVISION,
        "roots": all_roots(),
        "rootOwners": {
            "switchboard-session-payloads": ROOTS,
            "switchboard-session-calls": CALL_ROOTS,
        },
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
            },
            {
                "rule": READ_CALL_INTEGER_EXCEPTION,
                "detail": "JSON Schema accepts an integral JSON number such as 1.0 or 1e0 for attachmentGeneration, readVersion, limit, maxBytes, neededBytes, ordinal, partRevision, fromByte and fromHit. The Rust reader requires an integer token in the stated range."
            },
            {
                "rule": PAGE_ITEM_PLACES_EXCEPTION,
                "detail": "JSON Schema cannot compare one array item's field with the next. The Rust page reader refuses a page whose item places (order) do not strictly increase, so a reused or out-of-order place is refused."
            },
            {
                "rule": EMPTY_PAGE_EDGES_EXCEPTION,
                "detail": "The published schema does not tie the page's edges to its item count. The Rust page reader refuses an empty page unless both older and newer are exhausted (session-stream R53)."
            }
        ],
        "inherited": {
            "policy": "Inherited from workspace-ids. Each root includes the rules for the types it uses.",
            "types": [
                inherited(
                    "SessionOperationId",
                    vec!["LoadRequest", "LoadQuery", "LoadResponse"],
                    UUID_V7_SCHEMA,
                    "Requires a lower-case, hyphenated canonical RFC 4122 UUIDv7.",
                    &[],
                ),
                inherited(
                    "SessionId",
                    every_root_except(&[&["SearchRequest"][..],&without_address].concat()),
                    "String with 1 to 4096 characters, a pattern that excludes NUL, and x-maxUtf8Bytes set to 4096.",
                    "Requires 1 to 4096 UTF-8 bytes and refuses NUL.",
                    &[],
                ),
                inherited("WorkspaceId", vec!["StartOptionsRequest"], UUID_V7_SCHEMA, UUID_V7_READER, &[]),
                inherited("MachineId", every_root_except(&without_address), UUID_V7_SCHEMA, UUID_V7_READER, &[]),
                inherited(
                    "SessionRef",
                    vec!["Item", "SessionEventRecord", "PageResponse", "FollowFrame"],
                    "Closed object requiring machineId and sessionId with their inherited schema rules.",
                    "Requires the named pair and applies the inherited identifier readers.",
                    &[],
                ),
                inherited(
                    "AttachmentGeneration",
                    address_roots.clone(),
                    "Integer from 1 to 9007199254740991.",
                    "Requires an integer token from 1 to 2^53-1.",
                    &[READ_CALL_INTEGER_EXCEPTION],
                ),
                inherited(
                    "SessionReadAddress",
                    address_roots,
                    "Closed object requiring machineId, sessionId and attachmentGeneration with their inherited schema rules.",
                    "Requires the named triple and applies the inherited readers; the two-part pair is refused.",
                    &[],
                ),
                inherited(
                    "RouterRunId",
                    vec!["InspectResponse", "FollowRequest", "FollowFrame", "FollowEnd"],
                    UUID_V7_SCHEMA,
                    UUID_V7_READER,
                    &[],
                ),
                inherited(
                    "HistoryId",
                    vec![
                        "InspectResponse",
                        "PageRequest",
                        "PageResponse",
                        "FollowRequest",
                        "FollowFrame",
                        "FollowEnd",
                        "SearchResponse",
                        "WaitingApprovalsResponse",
                        "CommandRequest",
                        "CommandResponse",
                        "BeginStageRequest",
                        "StageResponse",
                    ],
                    UUID_V7_SCHEMA,
                    UUID_V7_READER,
                    &[],
                ),
                inherited(
                    "PinId",
                    vec![
                        "PageRequest",
                        "PageResponse",
                        "WaitingApprovalsRequest",
                        "WaitingApprovalsResponse",
                    ],
                    UUID_V7_SCHEMA,
                    UUID_V7_READER,
                    &[],
                ),
                inherited(
                    "SearchResultId",
                    vec!["SearchRequest", "SearchResponse"],
                    UUID_V7_SCHEMA,
                    UUID_V7_READER,
                    &[],
                ),
                inherited(
                    "ApprovalRequestId",
                    vec!["WaitingApprovalsResponse"],
                    UUID_V7_SCHEMA,
                    UUID_V7_READER,
                    &[],
                ),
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
        Some(&json!("session-read-contract-v1-r11"))
    );
    assert_eq!(
        manifest.get("roots"),
        Some(&json!([
            "Item",
            "SessionEventRecord",
            "LoadRequest",
            "LoadQuery",
            "InspectRequest",
            "InspectResponse",
            "PageRequest",
            "PageResponse",
            "FollowRequest",
            "FollowFrame",
            "FollowEnd",
            "SearchRequest",
            "SearchResponse",
            "WaitingApprovalsRequest",
            "WaitingApprovalsResponse",
            "LoadResponse",
            "CommandRequest",
            "CommandResponse",
            "CapabilitiesRequest",
            "CapabilitiesResponse",
            "StartOptionsRequest",
            "StartOptionsResponse",
            "SettingsChangeRequest",
            "SettingsChangeResponse",
            "BeginStageRequest",
            "StageResponse",
            "FilesFindRequest",
            "FilesFindResponse",
            "SideQuestionRequest",
            "SideQuestionCancelRequest",
            "SideQuestionStatusRequest",
            "SideQuestionResponse",
        ]))
    );
    assert_eq!(
        manifest.get("deferredRoots"),
        None,
        "every read call is a root"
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
        [
            "SessionOperationId",
            "SessionId",
            "WorkspaceId",
            "MachineId",
            "SessionRef",
            "AttachmentGeneration",
            "SessionReadAddress",
            "RouterRunId",
            "HistoryId",
            "PinId",
            "SearchResultId",
            "ApprovalRequestId"
        ]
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
            "bounded-text-full-bytes-ge-utf8-len",
            "read-call-integer-tokens",
            "page-item-places-increase",
            "empty-page-edges-exhausted"
        ]
    );
}

// Each inherited type's root list must be exactly the roots whose published schema
// defines it, so a reader of the manifest learns every place a rule applies.
#[test]
fn inherited_roots_match_the_published_schemas() {
    use super::contract_artifacts::read_contract_file;

    let manifest = manifest();
    for entry in manifest
        .pointer("/inherited/types")
        .and_then(Value::as_array)
        .unwrap()
    {
        let name = entry.get("name").and_then(Value::as_str).unwrap();
        let listed = entry
            .get("roots")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|root| root.as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        let defined = all_roots()
            .into_iter()
            .filter(|root| {
                read_contract_file(&format!("{root}.schema.json"))
                    .pointer(&format!("/$defs/{name}"))
                    .is_some()
            })
            .map(str::to_owned)
            .collect::<Vec<_>>();
        assert_eq!(listed, defined, "{name}: manifest roots");
    }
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
        schema.pointer("/$defs/SessionReadAddress/additionalProperties"),
        Some(&Value::Bool(false)),
    );

    for (pointer, case, value, accepted) in [
        (
            "/address/machineId",
            "trailing line feed",
            json!(format!("{OPERATION_ID}\n")),
            false,
        ),
        (
            "/address/machineId",
            "version 4",
            json!("01890f2e-7b4c-4cc0-98c4-000000000001"),
            false,
        ),
        ("/address/attachmentGeneration", "first", json!(1), true),
        (
            "/address/attachmentGeneration",
            "largest exact JSON integer",
            json!(9_007_199_254_740_991_u64),
            true,
        ),
        ("/address/attachmentGeneration", "zero", json!(0), false),
        (
            "/address/attachmentGeneration",
            "above 2^53-1",
            json!(9_007_199_254_740_992_u64),
            false,
        ),
        (
            "/address/attachmentGeneration",
            "negative",
            json!(-1),
            false,
        ),
        ("/address/attachmentGeneration", "text", json!("1"), false),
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
        ("/address/sessionId", "one byte", json!("x"), true),
        (
            "/address/sessionId",
            "4096 UTF-8 bytes",
            json!("é".repeat(2048)),
            true,
        ),
        (
            "/address/sessionId",
            "4097 UTF-8 bytes below the character limit",
            json!(format!("{}x", "é".repeat(2048))),
            false,
        ),
        ("/address/sessionId", "empty", json!(""), false),
        ("/address/sessionId", "NUL", json!("fixture\0value"), false),
        (
            "/address/sessionId",
            "internal newline",
            json!("line\nnext"),
            true,
        ),
        (
            "/address/sessionId",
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
