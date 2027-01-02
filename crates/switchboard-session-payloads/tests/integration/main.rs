#![expect(
    clippy::unwrap_used,
    reason = "Invalid literal fixtures and unexpectedly accepted wire values must fail the test at their call site."
)]

use std::fmt::Debug;

use serde::{Serialize, de::DeserializeOwned};
use switchboard_session_payloads::{LoadBody, LoadQuery, LoadRequest, LoadState};
use workspace_ids::{
    AttachmentGeneration, AttachmentGenerationError, SessionId, SessionIdError, SessionReadAddress,
    SessionRef,
};

mod contract_artifacts;
mod contract_item_fixtures;
mod contract_manifest;
mod contract_read_calls;
mod contract_refusals;
mod contract_schema;
mod contract_schema_semantics;
mod contract_typescript;
mod item_actions;
mod item_cut_text;
mod item_examples;
mod item_money;
mod item_numbers;
mod item_schema;
mod item_strictness;
mod reserved_seams;

const MACHINE_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000001";
const OPERATION_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000002";
const PAIR: &str =
    r#"{"machineId":"01890f2e-7b4c-7cc0-98c4-000000000001","sessionId":"native/thread"}"#;
const ADDRESS: &str = r#"{"machineId":"01890f2e-7b4c-7cc0-98c4-000000000001","sessionId":"native/thread","attachmentGeneration":3}"#;
const LOAD: &str = r#"{"address":{"machineId":"01890f2e-7b4c-7cc0-98c4-000000000001","sessionId":"native/thread","attachmentGeneration":3},"operationId":"01890f2e-7b4c-7cc0-98c4-000000000002"}"#;
const LOAD_BODY: &str =
    r#"{"operationId":"01890f2e-7b4c-7cc0-98c4-000000000002","state":"loading"}"#;

fn target() -> SessionRef {
    SessionRef {
        machine_id: MACHINE_ID.parse().unwrap(),
        session_id: "native/thread".parse().unwrap(),
    }
}

fn address() -> SessionReadAddress {
    SessionReadAddress {
        machine_id: MACHINE_ID.parse().unwrap(),
        session_id: "native/thread".parse().unwrap(),
        attachment_generation: AttachmentGeneration::try_from(3_u64).unwrap(),
    }
}

fn assert_wire<T: DeserializeOwned + Serialize + Debug + PartialEq>(wire: &str, expected: T) {
    assert_wire_normalized(wire, wire, &expected);
}

fn assert_wire_normalized<T: DeserializeOwned + Serialize + Debug + PartialEq>(
    incoming: &str,
    outgoing: &str,
    expected: &T,
) {
    let decoded: T = serde_json::from_str(incoming).unwrap();
    assert_eq!(&decoded, expected, "{incoming}");
    assert_eq!(serde_json::to_string(expected).unwrap(), outgoing);
}

fn assert_refused<T: DeserializeOwned + Debug>(wire: &str, path: &str, reason: &str) {
    let mut reader = serde_json::Deserializer::from_str(wire);
    let result = serde_path_to_error::deserialize::<_, T>(&mut reader);
    assert!(
        result.is_err(),
        "{wire}: expected {reason:?} at {path}, got {result:?}"
    );
    let error = result.unwrap_err();
    assert_eq!(error.path().to_string(), path, "{wire}: {error}");
    assert!(
        error.inner().to_string().contains(reason),
        "{wire}: expected {reason:?}, got {error}"
    );
}

#[test]
fn load_request_uses_exact_private_wire_shape() {
    let pair: SessionRef = serde_json::from_str(PAIR).unwrap();
    assert_eq!(pair, target());
    assert_eq!(serde_json::to_string(&pair).unwrap(), PAIR);
    assert_shape_refused::<SessionRef>(
        &PAIR.replace(
            r#""sessionId":"native/thread""#,
            r#""sessionId":"native/thread","endpoint":"legacy""#,
        ),
        "endpoint",
    );

    assert_load_contract(LoadRequest {
        side_lease_id: None,
        address: address(),
        operation_id: OPERATION_ID.parse().unwrap(),
    });
}

#[test]
fn load_query_uses_exact_private_wire_shape() {
    assert_load_contract(LoadQuery {
        side_lease_id: None,
        address: address(),
        operation_id: OPERATION_ID.parse().unwrap(),
    });
}

#[test]
fn load_body_names_the_operation_and_a_closed_state() {
    let expected = LoadBody {
        operation_id: OPERATION_ID.parse().unwrap(),
        state: LoadState::Loading,
    };
    assert_wire(LOAD_BODY, expected.clone());
    assert_wire(
        &LOAD_BODY.replace("loading", "loaded"),
        LoadBody {
            state: LoadState::Loaded,
            ..expected
        },
    );
    assert_refused::<LoadBody>(
        &LOAD_BODY.replace("loading", "failed"),
        "state",
        "unknown variant",
    );
    assert_refused::<LoadBody>(
        &LOAD_BODY.replace(r#""loading""#, r#"{"loading":null}"#),
        "state",
        "invalid type: map",
    );
    assert_refused::<LoadBody>(
        &LOAD_BODY.replace(r#","state":"loading""#, ""),
        ".",
        "missing field `state`",
    );
    assert_refused::<LoadBody>(
        &LOAD_BODY.replace(r#""state":"#, r#""error":null,"state":"#),
        "error",
        "unknown field `error`",
    );
}

fn assert_load_contract<T: DeserializeOwned + Serialize + Debug + PartialEq>(expected: T) {
    let load: T = serde_json::from_str(LOAD).unwrap();
    assert_eq!(load, expected);
    assert_eq!(serde_json::to_string(&load).unwrap(), LOAD);

    assert_shape_refused::<T>(
        &LOAD.replace(r#""operationId":"#, r#""extra":null,"operationId":"#),
        "extra",
    );
    assert_shape_refused::<T>(
        &LOAD.replace(r#""sessionId":"#, r#""extra":null,"sessionId":"#),
        "extra",
    );
    assert_shape_refused::<T>(
        &LOAD.replace(r#""sessionId":"#, r#""endpoint":"legacy","sessionId":"#),
        "endpoint",
    );
    assert_shape_refused::<T>(&format!(r#"{{"address":{ADDRESS}}}"#), "operationId");
    assert_shape_refused::<T>(
        &format!(r#"{{"address":false,"operationId":"{OPERATION_ID}"}}"#),
        "address",
    );
    assert_shape_refused::<T>(
        &format!(r#"{{"address":{ADDRESS},"operationId":7}}"#),
        "operationId",
    );
    // The two-part pair is not a read address: every call names the attachment generation.
    assert_shape_refused::<T>(
        &format!(r#"{{"address":{PAIR},"operationId":"{OPERATION_ID}"}}"#),
        "attachmentGeneration",
    );
    assert_shape_refused::<T>(
        &format!(r#"{{"target":{PAIR},"operationId":"{OPERATION_ID}"}}"#),
        "target",
    );
    for (generation, error) in [
        ("0", AttachmentGenerationError::Zero),
        (
            "9007199254740992",
            AttachmentGenerationError::AboveJsonSafeMaximum,
        ),
    ] {
        assert_shape_refused::<T>(
            &LOAD.replace(
                r#""attachmentGeneration":3"#,
                &format!(r#""attachmentGeneration":{generation}"#),
            ),
            &error.to_string(),
        );
    }
    let largest = LOAD.replace(
        r#""attachmentGeneration":3"#,
        r#""attachmentGeneration":9007199254740991"#,
    );
    let accepted: T = serde_json::from_str(&largest).unwrap();
    assert_eq!(serde_json::to_string(&accepted).unwrap(), largest);

    assert_shape_refused::<T>(
        &LOAD.replace(
            r#""operationId":"#,
            &format!(r#""operationId":"{OPERATION_ID}","operationId":"#),
        ),
        "duplicate field `operationId`",
    );
    assert_shape_refused::<T>(
        &LOAD.replace(
            r#""sessionId":"#,
            r#""sessionId":"native/thread","sessionId":"#,
        ),
        "duplicate field `sessionId`",
    );

    let longest = LOAD.replace("native/thread", &"x".repeat(4096));
    let accepted: T = serde_json::from_str(&longest).unwrap();
    assert_eq!(serde_json::to_string(&accepted).unwrap(), longest);
    let too_long = "x".repeat(4097);
    assert_eq!(SessionId::try_from(too_long.clone()), Err(SessionIdError));
    assert_shape_refused::<T>(
        &LOAD.replace("native/thread", &too_long),
        &SessionIdError.to_string(),
    );
}

fn assert_shape_refused<T: DeserializeOwned + Debug>(wire: &str, field_or_error: &str) {
    let mut reader = serde_json::Deserializer::from_str(wire);
    let result = serde_path_to_error::deserialize::<_, T>(&mut reader);
    assert!(result.is_err(), "must refuse {field_or_error}");
    let error = result.unwrap_err();
    assert!(
        error.path().to_string().contains(field_or_error)
            || error.inner().to_string().contains(field_or_error),
        "must name {field_or_error}, got {error}"
    );
}

#[test]
fn load_refuses_positional_objects() {
    let positional_load = r#"[{"machineId":"01890f2e-7b4c-7cc0-98c4-000000000001","sessionId":"native/thread","attachmentGeneration":3},"01890f2e-7b4c-7cc0-98c4-000000000002"]"#;
    let positional_address = r#"{"address":["01890f2e-7b4c-7cc0-98c4-000000000001","native/thread",3],"operationId":"01890f2e-7b4c-7cc0-98c4-000000000002"}"#;
    for (shape, wire) in [
        ("outer load", positional_load),
        ("read address", positional_address),
    ] {
        assert!(
            serde_json::from_str::<LoadRequest>(wire).is_err(),
            "LoadRequest must refuse positional {shape}"
        );
        assert!(
            serde_json::from_str::<LoadQuery>(wire).is_err(),
            "LoadQuery must refuse positional {shape}"
        );
    }
}
