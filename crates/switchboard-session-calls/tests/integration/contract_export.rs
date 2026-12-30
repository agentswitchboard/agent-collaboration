#![expect(
    clippy::panic,
    reason = "A root name the exporter does not publish, or a missing artifact, is a broken export and must stop it."
)]
//! The exporter for the read-call roots of the session read contract.
//!
//! The contract directory and its manifest belong to `switchboard-session-payloads`, which
//! validates every published example against its published schema. This crate owns the
//! read-call types, so it writes their schemas, examples and refusals there: in update mode
//! (`UPDATE_SESSION_READ_CONTRACT=1`) it writes them; otherwise it regenerates them in memory
//! and refuses any drift.

use std::{fs, path::PathBuf};

use schemars::{
    JsonSchema, Schema,
    generate::SchemaSettings,
    transform::{RecursiveTransform, ReplaceBoolSchemas},
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use switchboard_session_calls::session_client::{
    CapabilitiesRequest, CapabilitiesResponse, FilesFindRequest, FilesFindResponse,
    SettingsChangeRequest, SettingsChangeResponse, StartOptionsRequest, StartOptionsResponse,
};
use switchboard_session_calls::side_question::{
    SideQuestionCancelRequest, SideQuestionRequest, SideQuestionResponse, SideQuestionStatusRequest,
};
use switchboard_session_calls::{
    BeginStageRequest, CommandRequest, CommandResponse, FollowEnd, FollowFrame, FollowRequest,
    InspectRequest, InspectResponse, LoadResponse, PageRequest, PageResponse, SearchRequest,
    SearchResponse, StageResponse, WaitingApprovalsRequest, WaitingApprovalsResponse,
};

use super::read_call_examples::{
    RootExamples, follow_examples, inspect_examples, page_examples, refusals, search_examples,
    waiting_and_load_examples,
};

/// Must equal the manifest revision the payloads crate publishes.
const REVISION: &str = "session-read-contract-v1-r11";

/// The read-call roots this crate publishes, in manifest order.
const CALL_ROOTS: [&str; 28] = [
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

fn contract_directory() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../switchboard-session-payloads/contracts")
}

fn schema_for<T: JsonSchema>() -> Value {
    let mut object_schemas = ReplaceBoolSchemas::default();
    object_schemas.skip_additional_properties = true;
    serde_json::to_value(
        SchemaSettings::draft2020_12()
            .for_deserialize()
            .with_transform(object_schemas)
            .with_transform(RecursiveTransform(state_the_u32_ceiling))
            .into_generator()
            .into_root_schema_for::<T>(),
    )
    .unwrap()
}

// Schemars names a `u32` by its format, which a plain validator ignores. The Rust reader
// refuses anything above `u32::MAX`, so the published schema states that ceiling too.
fn state_the_u32_ceiling(schema: &mut Schema) {
    if schema.get("format").and_then(Value::as_str) == Some("uint32")
        && schema.get("maximum").is_none()
    {
        schema.insert("maximum".into(), u32::MAX.into());
    }
}

fn root_schema(root: &str) -> Value {
    match root {
        "CapabilitiesRequest" => schema_for::<CapabilitiesRequest>(),
        "CapabilitiesResponse" => schema_for::<CapabilitiesResponse>(),
        "StartOptionsRequest" => schema_for::<StartOptionsRequest>(),
        "StartOptionsResponse" => schema_for::<StartOptionsResponse>(),
        "SettingsChangeRequest" => schema_for::<SettingsChangeRequest>(),
        "SettingsChangeResponse" => schema_for::<SettingsChangeResponse>(),
        "BeginStageRequest" => schema_for::<BeginStageRequest>(),
        "StageResponse" => schema_for::<StageResponse>(),
        "FilesFindRequest" => schema_for::<FilesFindRequest>(),
        "SideQuestionRequest" => schema_for::<SideQuestionRequest>(),
        "SideQuestionCancelRequest" => schema_for::<SideQuestionCancelRequest>(),
        "SideQuestionStatusRequest" => schema_for::<SideQuestionStatusRequest>(),
        "SideQuestionResponse" => schema_for::<SideQuestionResponse>(),
        "FilesFindResponse" => schema_for::<FilesFindResponse>(),
        "InspectRequest" => schema_for::<InspectRequest>(),
        "InspectResponse" => schema_for::<InspectResponse>(),
        "PageRequest" => schema_for::<PageRequest>(),
        "PageResponse" => schema_for::<PageResponse>(),
        "FollowRequest" => schema_for::<FollowRequest>(),
        "FollowFrame" => schema_for::<FollowFrame>(),
        "FollowEnd" => schema_for::<FollowEnd>(),
        "SearchRequest" => schema_for::<SearchRequest>(),
        "SearchResponse" => schema_for::<SearchResponse>(),
        "WaitingApprovalsRequest" => schema_for::<WaitingApprovalsRequest>(),
        "WaitingApprovalsResponse" => schema_for::<WaitingApprovalsResponse>(),
        "CommandRequest" => schema_for::<CommandRequest>(),
        "CommandResponse" => schema_for::<CommandResponse>(),
        "LoadResponse" => schema_for::<LoadResponse>(),
        other => panic!("{other} is not a published read-call root"),
    }
}

// Reads a published example with the Rust type and writes it again. Byte-for-byte
// literal round trips are the literal tests' job; key order here is the artifact's.
fn round_trip<T: DeserializeOwned + Serialize>(value: &Value) -> Value {
    let decoded: T = serde_json::from_value(value.clone()).unwrap();
    let written = serde_json::to_string(&decoded).unwrap();
    let again: T = serde_json::from_str(&written).unwrap();
    assert_eq!(
        serde_json::to_string(&again).unwrap(),
        written,
        "the Rust reader and writer must agree byte for byte"
    );
    serde_json::from_str(&written).unwrap()
}

fn read_back(root: &str, value: &Value) -> Value {
    match root {
        "CapabilitiesRequest" => round_trip::<CapabilitiesRequest>(value),
        "CapabilitiesResponse" => round_trip::<CapabilitiesResponse>(value),
        "StartOptionsRequest" => round_trip::<StartOptionsRequest>(value),
        "StartOptionsResponse" => round_trip::<StartOptionsResponse>(value),
        "SettingsChangeRequest" => round_trip::<SettingsChangeRequest>(value),
        "SettingsChangeResponse" => round_trip::<SettingsChangeResponse>(value),
        "BeginStageRequest" => round_trip::<BeginStageRequest>(value),
        "StageResponse" => round_trip::<StageResponse>(value),
        "FilesFindRequest" => round_trip::<FilesFindRequest>(value),
        "SideQuestionRequest" => round_trip::<SideQuestionRequest>(value),
        "SideQuestionCancelRequest" => round_trip::<SideQuestionCancelRequest>(value),
        "SideQuestionStatusRequest" => round_trip::<SideQuestionStatusRequest>(value),
        "SideQuestionResponse" => round_trip::<SideQuestionResponse>(value),
        "FilesFindResponse" => round_trip::<FilesFindResponse>(value),
        "InspectRequest" => round_trip::<InspectRequest>(value),
        "InspectResponse" => round_trip::<InspectResponse>(value),
        "PageRequest" => round_trip::<PageRequest>(value),
        "PageResponse" => round_trip::<PageResponse>(value),
        "FollowRequest" => round_trip::<FollowRequest>(value),
        "FollowFrame" => round_trip::<FollowFrame>(value),
        "FollowEnd" => round_trip::<FollowEnd>(value),
        "SearchRequest" => round_trip::<SearchRequest>(value),
        "SearchResponse" => round_trip::<SearchResponse>(value),
        "WaitingApprovalsRequest" => round_trip::<WaitingApprovalsRequest>(value),
        "WaitingApprovalsResponse" => round_trip::<WaitingApprovalsResponse>(value),
        "CommandRequest" => round_trip::<CommandRequest>(value),
        "CommandResponse" => round_trip::<CommandResponse>(value),
        "LoadResponse" => round_trip::<LoadResponse>(value),
        other => panic!("{other} is not a published read-call root"),
    }
}

// The published reason drops serde's " at line N column M" suffix, as the payloads exporter
// does: the column depends on the input's key order, which changes when another crate turns
// on serde_json's insertion-order feature, so it would make the artifact differ by build.
fn refusal_of<T: DeserializeOwned + std::fmt::Debug>(input: &Value) -> (String, String) {
    let wire = serde_json::to_string(input).unwrap();
    let mut reader = serde_json::Deserializer::from_str(&wire);
    let error = serde_path_to_error::deserialize::<_, T>(&mut reader).unwrap_err();
    let error_text = error.inner().to_string();
    let reason = error_text
        .rsplit_once(" at line ")
        .map_or(error_text.as_str(), |(message, _)| message);
    (error.path().to_string(), reason.to_owned())
}

fn rust_refusal(root: &str, input: &Value) -> (String, String) {
    match root {
        "FollowEnd" => refusal_of::<FollowEnd>(input),
        "InspectResponse" => refusal_of::<InspectResponse>(input),
        "PageRequest" => refusal_of::<PageRequest>(input),
        "PageResponse" => refusal_of::<PageResponse>(input),
        "SearchResponse" => refusal_of::<SearchResponse>(input),
        other => panic!("no refusal reader for {other}"),
    }
}

fn all_examples() -> Result<Vec<RootExamples>, Box<dyn std::error::Error>> {
    let mut roots = Vec::new();
    roots.extend(inspect_examples());
    roots.extend(page_examples());
    roots.extend(follow_examples());
    roots.extend(search_examples());
    roots.extend(waiting_and_load_examples());
    roots.extend(super::read_call_examples::saved_control_examples()?);
    roots.extend(super::read_call_examples::session_client_examples()?);
    roots.extend(super::read_call_examples::files_examples()?);
    roots.extend(super::read_call_examples::side_question_examples()?);
    Ok(roots)
}

#[test]
fn read_call_contract_artifacts_match_generation() {
    let roots = all_examples().unwrap();
    assert_eq!(
        roots.iter().map(|root| root.root).collect::<Vec<_>>(),
        CALL_ROOTS,
        "every read-call root has examples, in manifest order"
    );

    for root in &roots {
        let mut names = std::collections::BTreeSet::new();
        let rows = root
            .examples
            .iter()
            .map(|(name, value)| {
                assert!(
                    names.insert(*name),
                    "{}: duplicate example {name}",
                    root.root
                );
                assert_eq!(&read_back(root.root, value), value, "{}: {name}", root.root);
                json!({"name": name, "value": value})
            })
            .collect::<Vec<_>>();
        check_artifact(
            &format!("{}.schema.json", root.root),
            &root_schema(root.root),
        );
        check_artifact(
            &format!("{}.fixtures.json", root.root),
            &json!({"revision": REVISION, "examples": rows}),
        );
    }

    let mut by_root: std::collections::BTreeMap<&str, Vec<Value>> = Default::default();
    for refusal in refusals() {
        let (path, reason) = rust_refusal(refusal.root, &refusal.input);
        assert_eq!(path, refusal.path, "{}: {}", refusal.root, refusal.name);
        assert!(
            reason.contains(refusal.reason),
            "{}: {}: expected {:?}, got {reason}",
            refusal.root,
            refusal.name,
            refusal.reason
        );
        let mut row = json!({
            "name": refusal.name,
            "root": refusal.root,
            "input": refusal.input,
            "path": path,
            "reason": reason,
            "schemaExpressible": refusal.schema_exception.is_none(),
        });
        if let (Some(exception), Some(fields)) = (refusal.schema_exception, row.as_object_mut()) {
            fields.insert("schemaException".into(), exception.into());
        }
        by_root.entry(refusal.root).or_default().push(row);
    }
    for (root, rows) in by_root {
        check_artifact(
            &format!("{root}.negatives.json"),
            &json!({"revision": REVISION, "examples": rows}),
        );
    }
}

fn check_artifact(name: &str, expected: &Value) {
    let path = contract_directory().join(name);
    let expected_bytes = artifact_bytes(expected);
    if std::env::var_os("UPDATE_SESSION_READ_CONTRACT").as_deref()
        == Some(std::ffi::OsStr::new("1"))
    {
        fs::write(&path, &expected_bytes).unwrap();
    }
    let existing = fs::read(&path).unwrap_or_else(|_| {
        panic!("{name}: missing, regenerate with UPDATE_SESSION_READ_CONTRACT=1")
    });
    assert!(
        existing == expected_bytes,
        "{name}: contract drift, regenerate with UPDATE_SESSION_READ_CONTRACT=1"
    );
}

// The same layout the payloads exporter writes: sorted keys, one example per line.
fn artifact_bytes(value: &Value) -> Vec<u8> {
    let mut canonical = value.clone();
    canonical.sort_all_objects();
    let rows = |entries: &[Value]| {
        entries
            .iter()
            .map(|entry| serde_json::to_string(entry).unwrap())
            .collect::<Vec<_>>()
            .join(",\n")
    };
    let envelope = canonical.as_object().and_then(|object| {
        let examples = object.get("examples")?.as_array()?;
        let revision = object.get("revision")?.as_str()?;
        (object.len() == 2).then_some((examples, revision))
    });
    let output = if let Some((examples, revision)) = envelope {
        format!(
            "{{\"examples\":[\n{}\n],\"revision\":{}}}\n",
            rows(examples),
            serde_json::to_string(revision).unwrap()
        )
    } else {
        format!("{}\n", serde_json::to_string_pretty(&canonical).unwrap())
    };
    output.into_bytes()
}
