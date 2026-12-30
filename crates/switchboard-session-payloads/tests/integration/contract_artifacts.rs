use std::{fs, path::Path};

use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use switchboard_session_payloads::{
    AssistantBody, FirstSeenAtMs, Item, LoadQuery, LoadRequest, RawInput, SessionEventRecord,
    ToolAction, ToolState,
};

use super::{
    OPERATION_ID, address,
    contract_item_fixtures::{
        ItemExamples, assistant_item, money_item, tool_item, user_item, whole,
    },
    contract_manifest::{CALL_ROOTS, CALL_ROOTS_WITH_REFUSALS, REVISION, ROOTS, manifest},
    contract_refusals::{RefusedExample, refused_event_records, refused_items},
    contract_schema::{contract_validator, schema_for},
    item_actions, item_examples,
    reserved_seams::{MADE_UP_REQUEST_ID, event_record},
};

#[derive(Serialize)]
struct ReadExample {
    name: &'static str,
    input: Value,
    canonical: Value,
}

/// An example file: its rows and the one contract revision they were written at.
fn envelope(examples: Value) -> Value {
    json!({"revision": REVISION, "examples": examples})
}

// This test is the single exporter: in update mode it writes every contract
// file; otherwise it regenerates them in memory and refuses any drift.
#[test]
fn session_read_contract_artifacts_match_generation() {
    let item_schema = schema_for::<Item>();
    let event_schema = schema_for::<SessionEventRecord>();
    let load_request_schema = schema_for::<LoadRequest>();
    let load_query_schema = schema_for::<LoadQuery>();
    let item_validator = contract_validator(&item_schema);
    let event_validator = contract_validator(&event_schema);
    let examples = accepted_items();
    check_item_fixture_inventory(&examples);

    for fixture in &examples.fixtures {
        check_accepted(&fixture.name, &fixture.value, &item_validator);
    }

    let negatives = refused_items(&item_validator);
    let event_negatives = refused_event_records(&event_validator);
    let reads = output_reads(&item_validator);
    check_read_and_refusal_inventory(&reads, &negatives, &event_negatives);
    use switchboard_session_payloads::{SessionEventPayload, TurnOutcome, TurnState};
    let turn = |state, outcome| SessionEventRecord {
        payload: SessionEventPayload::TurnChanged {
            turn_id: "turn-a".parse().unwrap(),
            state,
            outcome,
        },
        ..event_record("")
    };
    let approvals = |turn_id| SessionEventRecord {
        payload: SessionEventPayload::ApprovalsChanged { turn_id },
        ..event_record("")
    };
    let events = [
        ("turn-running", turn(TurnState::Running, None)),
        ("turn-ended", turn(TurnState::Ended, None)),
        ("turn-lost", turn(TurnState::Ended, Some(TurnOutcome::Lost))),
        ("turn-interrupted", turn(TurnState::Interrupted, None)),
        (
            "approvals-changed",
            approvals(Some("turn-a".parse().unwrap())),
        ),
        ("approvals-without-turn", approvals(None)),
        ("event-without-cause", event_record("")),
        ("event-with-made-up-cause", event_record(MADE_UP_REQUEST_ID)),
    ];
    for (name, event) in &events {
        check_accepted(name, event, &event_validator);
    }
    let load_request = LoadRequest {
        side_lease_id: None,
        address: address(),
        operation_id: OPERATION_ID.parse().unwrap(),
    };
    let load_query = LoadQuery {
        side_lease_id: None,
        address: address(),
        operation_id: OPERATION_ID.parse().unwrap(),
    };
    check_accepted(
        "load-request",
        &load_request,
        &contract_validator(&load_request_schema),
    );
    check_accepted(
        "load-query",
        &load_query,
        &contract_validator(&load_query_schema),
    );

    let event_fixtures = events
        .iter()
        .map(|(name, value)| json!({"name": name, "value": value}))
        .collect::<Vec<_>>();
    for (name, value) in [
        ("Item.schema.json", item_schema),
        ("SessionEventRecord.schema.json", event_schema),
        ("LoadRequest.schema.json", load_request_schema),
        ("LoadQuery.schema.json", load_query_schema),
        ("Item.fixtures.json", envelope(json!(examples.fixtures))),
        ("Item.negatives.json", envelope(json!(negatives))),
        ("Item.reads.json", envelope(json!(reads))),
        (
            "SessionEventRecord.fixtures.json",
            envelope(json!(event_fixtures)),
        ),
        (
            "SessionEventRecord.negatives.json",
            envelope(json!(event_negatives)),
        ),
        (
            "LoadRequest.fixtures.json",
            envelope(json!([{"name":"load-request","value":load_request}])),
        ),
        (
            "LoadQuery.fixtures.json",
            envelope(json!([{"name":"load-query","value":load_query}])),
        ),
        ("session-read-contract.json", manifest()),
    ] {
        check_artifact(name, &value);
    }
    check_contract_file_inventory();
    check_one_revision_on_disk();
}

/// The files this crate's exporter writes.
const PAYLOAD_CONTRACT_FILES: [&str; 12] = [
    "Item.schema.json",
    "SessionEventRecord.schema.json",
    "LoadRequest.schema.json",
    "LoadQuery.schema.json",
    "Item.fixtures.json",
    "Item.negatives.json",
    "Item.reads.json",
    "SessionEventRecord.fixtures.json",
    "SessionEventRecord.negatives.json",
    "LoadRequest.fixtures.json",
    "LoadQuery.fixtures.json",
    "session-read-contract.json",
];

/// The TypeScript generated from every published schema.
pub(super) const TYPESCRIPT_FILE: &str = "session-read-contract.ts";

/// Every file in the contract directory: this crate's, the read-call exporter's, and the
/// generated TypeScript.
fn contract_files() -> std::collections::BTreeSet<String> {
    PAYLOAD_CONTRACT_FILES
        .iter()
        .map(|name| (*name).to_owned())
        .chain(CALL_ROOTS.iter().flat_map(|root| {
            [
                format!("{root}.schema.json"),
                format!("{root}.fixtures.json"),
            ]
        }))
        .chain(
            CALL_ROOTS_WITH_REFUSALS
                .iter()
                .map(|root| format!("{root}.negatives.json")),
        )
        .chain([TYPESCRIPT_FILE.to_owned()])
        .collect()
}

fn contract_directory() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("contracts")
}

pub(super) fn read_contract_file(name: &str) -> Value {
    let bytes = fs::read(contract_directory().join(name));
    assert!(bytes.is_ok(), "{name}: missing contract file");
    let value = serde_json::from_slice(&bytes.unwrap());
    assert!(value.is_ok(), "{name}: invalid contract JSON");
    value.unwrap()
}

fn check_contract_file_inventory() {
    let actual = fs::read_dir(contract_directory())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(
        actual,
        contract_files(),
        "session-read contract file inventory"
    );
    for root in ROOTS.into_iter().chain(CALL_ROOTS) {
        assert!(
            actual.contains(&format!("{root}.schema.json")),
            "{root}: every exported root has a schema"
        );
        assert!(
            actual.contains(&format!("{root}.fixtures.json")),
            "{root}: every exported root has examples"
        );
    }
}

// Read back from disk so a hand-edited file with a stale revision is caught
// even when its examples are otherwise unchanged.
fn check_one_revision_on_disk() {
    let directory = contract_directory();
    let manifest: Value =
        serde_json::from_slice(&fs::read(directory.join("session-read-contract.json")).unwrap())
            .unwrap();
    let revision = manifest.get("revision").and_then(Value::as_str).unwrap();
    assert_eq!(revision, REVISION);
    for name in contract_files().iter().filter(|name| {
        name.ends_with(".json")
            && !name.ends_with(".schema.json")
            && *name != "session-read-contract.json"
    }) {
        let file: Value = serde_json::from_slice(&fs::read(directory.join(name)).unwrap()).unwrap();
        assert_eq!(
            file.get("revision").and_then(Value::as_str),
            Some(revision),
            "{name}: example revision must equal the manifest revision"
        );
    }
}

fn check_accepted<T>(name: &str, expected: &T, validator: &jsonschema::Validator)
where
    T: Serialize + DeserializeOwned + Eq + std::fmt::Debug,
{
    let wire = serde_json::to_string(expected).unwrap();
    assert_eq!(
        serde_json::from_str::<T>(&wire).unwrap(),
        *expected,
        "{name}"
    );
    let encoded = serde_json::from_str(&wire).unwrap();
    assert!(
        validator.is_valid(&encoded),
        "{name} fails the schema: {encoded}"
    );
}

fn accepted_items() -> ItemExamples {
    let mut examples = ItemExamples::default();
    item_examples::collect_examples(&mut examples);
    item_actions::collect_examples(&mut examples);

    let mut zero = user_item();
    zero.first_seen_at_ms = FirstSeenAtMs::try_from(0).unwrap();
    examples.add("zero-order-and-zero-time", zero);

    let mut maximum = user_item();
    maximum.order = u64::MAX.into();
    maximum.first_seen_at_ms = FirstSeenAtMs::try_from(FirstSeenAtMs::MAX).unwrap();
    examples.add("maximum-order-and-maximum-time", maximum);

    let limit = "é".repeat(128);
    let mut at_id_limit = assistant_item(AssistantBody::Message {
        text: whole("Hello"),
    });
    at_id_limit.id = limit.parse().unwrap();
    at_id_limit.turn = Some(limit.parse().unwrap());
    if let switchboard_session_payloads::ItemBody::Assistant { group, .. } = &mut at_id_limit.body {
        group.id = limit.parse().unwrap();
    }
    examples.add("identifiers-at-utf8-byte-limit", at_id_limit);

    examples.add(
        "money-preserves-fractional-zeros",
        money_item("0.0100", "USD"),
    );
    let raw = examples.add(
        "raw-numeric-sequence-and-epoch",
        tool_item(
            ToolAction::Other {
                input: RawInput::Value {
                    value: json!({"sequence": 42, "epoch": 7}),
                },
            },
            ToolState::Pending,
        ),
    );
    raw.description =
        Some("Raw sequence and epoch are ordinary JSON numbers. The item order uses decimal text.");
    examples
}

fn check_item_fixture_inventory(examples: &ItemExamples) {
    let names: std::collections::BTreeSet<_> = examples
        .fixtures
        .iter()
        .map(|fixture| fixture.name.as_str())
        .collect();
    assert_eq!(
        names.len(),
        examples.fixtures.len(),
        "duplicate fixture name"
    );
    let expected = std::collections::BTreeSet::from([
        "shell-completed",
        "file-change-old-and-new-and-path-only",
        "raw-opaque-object",
        "raw-null",
        "raw-array",
        "raw-too-large",
        "action-unreported",
        "raw-input-unreported",
        "raw-empty-object",
        "tool-pending",
        "tool-running",
        "tool-failed",
        "tool-declined",
        "completed-error-text",
        "output-absent",
        "output-empty",
        "output-cut",
        "message-cut",
        "thinking-cut",
        "shell-command-title-and-locations-cut",
        "file-diff-cut",
        "file-change-path-cut-and-changes-omitted",
        "shell-source-name-and-folder-cut",
        "oversized-notice",
        "two-assistant-groups-1",
        "two-assistant-groups-2",
        "tool-only-group",
        "user-message",
        "user-message-sender-filled",
        "session-notice",
        "session-setting-change",
        "other-assistant",
        "other-session",
        "ordered-plan",
        "plan-priority-omitted",
        "usage-count",
        "usage-money",
        "other-tool-completed",
        "other-tool-failed",
        "file-read-range",
        "file-read-without-range",
        "search-file-names",
        "search-file-contents",
        "search-web",
        "fetch",
        "sub-agent-with-child",
        "sub-agent-without-child",
        "file-patch-and-move",
        "zero-order-and-zero-time",
        "maximum-order-and-maximum-time",
        "identifiers-at-utf8-byte-limit",
        "money-preserves-fractional-zeros",
        "raw-numeric-sequence-and-epoch",
    ]);
    assert_eq!(names, expected, "public Item fixture inventory");
}

fn check_read_and_refusal_inventory(
    reads: &[ReadExample],
    refusals: &[RefusedExample],
    event_refusals: &[RefusedExample],
) {
    assert_eq!(
        reads.iter().map(|case| case.name).collect::<Vec<_>>(),
        ["detail-omitted", "detail-null", "detail-empty"],
    );
    assert_eq!(
        refusals.iter().map(|case| case.name).collect::<Vec<_>>(),
        [
            "order-leading-zero",
            "order-overflow",
            "id-over-utf8-byte-limit",
            "id-control-character",
            "money-invalid-text",
            "currency-over-utf8-byte-limit",
            "line-range-zero-first-line",
            "line-range-zero-line-count",
            "first-seen-over-maximum",
            "first-seen-negative",
            "first-seen-fractional",
            "first-seen-integral-float-token",
            "first-seen-required",
            "bounded-text-cut-without-full-bytes",
            "bounded-text-whole-with-full-bytes",
            "bounded-text-full-bytes-below-kept-utf8",
            "user-sender-required",
            "user-sender-null",
        ],
    );
    assert_eq!(
        event_refusals
            .iter()
            .map(|case| case.name)
            .collect::<Vec<_>>(),
        [
            "request-id-required",
            "request-id-null",
            "format-version-over-u32",
            "format-version-integral-float-token",
        ],
    );
}

pub(super) fn replace_field(value: &mut Value, pointer: &str, changed: Value) {
    *value.pointer_mut(pointer).unwrap() = changed;
}

fn output_reads(validator: &jsonschema::Validator) -> Vec<ReadExample> {
    let absent = tool_item(
        ToolAction::NotReported,
        ToolState::Completed {
            output: None,
            exit_code: None,
        },
    );
    let empty = tool_item(
        ToolAction::NotReported,
        ToolState::Completed {
            output: Some(whole("")),
            exit_code: None,
        },
    );
    let mut null = json!(&absent);
    null.pointer_mut("/body/body/call/state")
        .unwrap()
        .as_object_mut()
        .unwrap()
        .insert("output".into(), Value::Null);
    [
        ("detail-omitted", json!(&absent), &absent),
        ("detail-null", null, &absent),
        ("detail-empty", json!(&empty), &empty),
    ]
    .into_iter()
    .map(|(name, input, canonical)| {
        assert!(
            validator.is_valid(&input),
            "{name}: schema refused the input"
        );
        let decoded: Item = serde_json::from_value(input.clone()).unwrap();
        assert_eq!(&decoded, canonical, "{name}");
        ReadExample {
            name,
            input,
            canonical: json!(canonical),
        }
    })
    .collect()
}

fn check_artifact(name: &str, expected: &Value) {
    let directory = contract_directory();
    let path = directory.join(name);
    let expected_bytes = artifact_bytes(expected);
    if std::env::var_os("UPDATE_SESSION_READ_CONTRACT").as_deref()
        == Some(std::ffi::OsStr::new("1"))
    {
        fs::create_dir_all(directory).unwrap();
        fs::write(&path, &expected_bytes).unwrap();
    }

    let existing_result = fs::read(&path);
    assert!(
        existing_result.is_ok(),
        "{name}: missing contract file, regenerate with UPDATE_SESSION_READ_CONTRACT=1"
    );
    let existing_bytes = existing_result.unwrap();
    let actual = serde_json::from_slice::<Value>(&existing_bytes);
    assert!(actual.is_ok(), "{name}: invalid contract JSON");
    assert!(
        &actual.unwrap() == expected,
        "{name}: contract structure drift, regenerate with UPDATE_SESSION_READ_CONTRACT=1"
    );
    assert!(
        existing_bytes == expected_bytes,
        "{name}: contract byte drift, regenerate with UPDATE_SESSION_READ_CONTRACT=1"
    );
}

fn rows(entries: &[Value]) -> String {
    entries
        .iter()
        .map(|entry| serde_json::to_string(entry).unwrap())
        .collect::<Vec<_>>()
        .join(",\n")
}

fn artifact_bytes(value: &Value) -> Vec<u8> {
    let mut canonical = value.clone();
    // Cargo can unify serde_json's insertion-order feature from another crate.
    canonical.sort_all_objects();
    let examples_envelope = canonical.as_object().and_then(|object| {
        let examples = object.get("examples")?.as_array()?;
        let revision = object.get("revision")?.as_str()?;
        (object.len() == 2).then_some((examples, revision))
    });
    let output = if let Some((examples, revision)) = examples_envelope {
        format!(
            "{{\"examples\":[\n{}\n],\"revision\":{}}}\n",
            rows(examples),
            serde_json::to_string(revision).unwrap()
        )
    } else if let Some(entries) = canonical.as_array() {
        format!("[\n{}\n]\n", rows(entries))
    } else {
        format!("{}\n", serde_json::to_string_pretty(&canonical).unwrap())
    };
    output.into_bytes()
}

#[test]
fn contract_writer_sorts_nested_keys_independently_of_insertion_order() {
    let ascending = json!({"a": [{"a": 1, "z": 2}, {"a": 3, "z": 4}], "z": 5});
    let descending = json!({"z": 5, "a": [{"z": 2, "a": 1}, {"z": 4, "a": 3}]});
    assert_eq!(artifact_bytes(&ascending), artifact_bytes(&descending));

    let expected_rows = b"[\n{\"a\":[{\"a\":1,\"z\":2},{\"a\":3,\"z\":4}],\"z\":5},\ntrue\n]\n";
    assert_eq!(artifact_bytes(&json!([ascending, true])), expected_rows);
    assert_eq!(artifact_bytes(&json!([descending, true])), expected_rows);
}

#[test]
fn contract_writer_puts_one_example_per_line_inside_its_revision_envelope() {
    let written = artifact_bytes(&json!({"revision": "r", "examples": [{"b": 1, "a": 2}, true]}));
    assert_eq!(
        String::from_utf8(written).unwrap(),
        "{\"examples\":[\n{\"a\":2,\"b\":1},\ntrue\n],\"revision\":\"r\"}\n"
    );
    let written = artifact_bytes(&json!({"revision": "r", "examples": [{"b": 1}]}));
    assert_eq!(
        serde_json::from_slice::<Value>(&written).unwrap(),
        json!({"revision": "r", "examples": [{"b": 1}]})
    );
}
