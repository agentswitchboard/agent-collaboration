#![expect(
    clippy::unwrap_used,
    reason = "Invalid literal fixtures and unexpectedly accepted wire values must fail the test at their call site."
)]

mod account_wire;
mod contract_export;
mod follow_wire;
mod position_wire;
mod read_call_examples;
mod read_calls_wire;
mod read_endings_wire;
mod read_properties;
mod watch_wire;

use std::fmt::Debug;

use serde::{Serialize, de::DeserializeOwned};
use workspace_ids::{AttachmentGeneration, SessionReadAddress};

const MACHINE_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000001";
const RUN_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000003";
const HISTORY_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000004";
const PIN_ID: &str = "01890f2e-7b4c-7cc0-98c4-000000000005";
const POSITION: &str = r#"{"target":{"machineId":"01890f2e-7b4c-7cc0-98c4-000000000001","sessionId":"native/thread"},"routerRunId":"01890f2e-7b4c-7cc0-98c4-000000000003","historyEpoch":"0","after":"18446744073709551615"}"#;
/// The read address every literal below names, written by hand.
const ADDRESS: &str = r#"{"machineId":"01890f2e-7b4c-7cc0-98c4-000000000001","sessionId":"native/thread","attachmentGeneration":2}"#;

fn target() -> workspace_ids::SessionRef {
    workspace_ids::SessionRef {
        machine_id: MACHINE_ID.parse().unwrap(),
        session_id: "native/thread".parse().unwrap(),
    }
}

fn address() -> SessionReadAddress {
    SessionReadAddress {
        machine_id: MACHINE_ID.parse().unwrap(),
        session_id: "native/thread".parse().unwrap(),
        attachment_generation: AttachmentGeneration::try_from(2_u64).unwrap(),
    }
}

fn position() -> switchboard_session_calls::Continuation {
    switchboard_session_calls::Continuation {
        target: target(),
        router_run_id: RUN_ID.parse().unwrap(),
        history_epoch: 0.into(),
        after: u64::MAX.into(),
    }
}

/// A hand-written literal reads to the expected value and writes back byte for byte.
fn assert_literal<T: DeserializeOwned + Serialize + Debug + PartialEq>(wire: &str, expected: &T) {
    let decoded: T = serde_json::from_str(wire).unwrap();
    assert_eq!(&decoded, expected, "{wire}");
    assert_eq!(serde_json::to_string(expected).unwrap(), wire);
}

fn assert_wire_refused<T: DeserializeOwned + Debug>(wire: &str, field: &str, reason: &str) {
    let mut reader = serde_json::Deserializer::from_str(wire);
    let result = serde_path_to_error::deserialize::<_, T>(&mut reader);
    assert!(result.is_err(), "must refuse {field}: {reason}: {wire}");
    let error = result.unwrap_err();
    let message = error.inner().to_string();
    assert!(
        error.path().to_string().contains(field) || message.contains(field),
        "must name {field}, got {error}"
    );
    assert!(message.contains(reason), "must carry {reason}, got {error}");
}
