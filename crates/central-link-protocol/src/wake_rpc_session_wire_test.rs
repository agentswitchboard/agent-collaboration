//! The wake calls on the machine link: registered to Central, sent by a session with its
//! secret and nothing that names a caller, decoded only from their named form, and never
//! printing the secret.
use super::first_fire_tests::wait;
use super::tests::{OPERATION, SESSION, WAKE, WakeCall, cancel, command, organization};
use super::{WaitWakeFirstFireRpc, WakeCommandRpc};
use crate::{
    CentralCall, CentralLinkRpc, DataFrame, FrameDirection, LinkFrame, ProtocolError, decode_text,
    encode_text,
};
use fleet_rpc::Envelope;
use serde_json::{Value, json};

const CORRELATION: &str = "019f0000-0000-7000-8000-0000000000c9";

/// The call frame that carries `call` to Central.
fn frame(call: CentralCall) -> LinkFrame {
    LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: CORRELATION.parse().unwrap(),
        request: Box::new(call),
    })
}

fn wire(frame: &LinkFrame) -> Value {
    serde_json::from_str(&encode_text(frame, FrameDirection::ToCentral).unwrap()).unwrap()
}

fn decode(wire: &Value) -> Result<LinkFrame, ProtocolError> {
    decode_text(&wire.to_string(), FrameDirection::ToCentral)
}

#[test]
fn both_wake_calls_are_registered_to_central_and_round_trip_by_name() {
    // Arrange
    let command = frame(WakeCommandRpc::request(Envelope {
        target: organization(),
        body: command(cancel(OPERATION, WAKE)),
    }));
    let waited = frame(WaitWakeFirstFireRpc::request(Envelope {
        target: organization(),
        body: wait(json!({"waitId": OPERATION, "wakeId": WAKE, "afterCursor": "obs-1"})),
    }));

    // Act
    let command_wire = wire(&command);
    let wait_wire = wire(&waited);

    // Assert: each is named, carries the session id, secret and input, and decodes back.
    let secret = super::tests::secret().expose_secret().to_owned();
    assert_eq!(
        command_wire["request"],
        json!({"call": "wakeCommand", "envelope": {"target": organization(), "body": {
            "sessionId": SESSION, "secret": secret,
            "input": {"kind": "cancel", "operationId": OPERATION, "wakeId": WAKE,
                      "expectedChangeId": null},
        }}})
    );
    assert_eq!(
        wait_wire["request"],
        json!({"call": "waitWakeFirstFire", "envelope": {"target": organization(), "body": {
            "sessionId": SESSION, "secret": secret,
            "input": {"waitId": OPERATION, "wakeId": WAKE, "timeoutSeconds": 60,
                      "afterCursor": "obs-1"},
        }}})
    );
    assert_eq!(decode(&command_wire).unwrap(), command);
    assert_eq!(decode(&wait_wire).unwrap(), waited);
    assert!(matches!(
        decode_text(&command_wire.to_string(), FrameDirection::ToRouter),
        Err(ProtocolError::WrongDirection)
    ));
}

#[test]
fn a_wake_call_naming_a_caller_or_any_other_field_is_refused() {
    // Arrange: the call a live session sends, then the same call with one more field.
    let sent = wire(&frame(WakeCommandRpc::request(Envelope {
        target: organization(),
        body: command(cancel(OPERATION, WAKE)),
    })));
    let owner = json!({"kind": "owner", "personId": OPERATION});
    let mut with_caller = sent.clone();
    with_caller["request"]["envelope"]["body"]["caller"] = owner.clone();
    let mut caller_in_input = sent.clone();
    caller_in_input["request"]["envelope"]["body"]["input"]["caller"] = owner;
    let mut as_sequence = sent.clone();
    let body = sent["request"]["envelope"]["body"].clone();
    as_sequence["request"]["envelope"]["body"] =
        json!([body["sessionId"], body["secret"], body["input"]]);
    let mut without_secret = sent.clone();
    without_secret["request"]["envelope"]["body"]
        .as_object_mut()
        .unwrap()
        .remove("secret");
    let mut short_secret = sent.clone();
    short_secret["request"]["envelope"]["body"]["secret"] = json!("c2hvcnQ");

    // Act and assert: only the named call itself decodes.
    assert!(decode(&sent).is_ok());
    for refused in [
        with_caller,
        caller_in_input,
        as_sequence,
        without_secret,
        short_secret,
    ] {
        assert!(
            matches!(decode(&refused), Err(ProtocolError::Json(_))),
            "{refused}"
        );
    }
}

#[test]
fn a_wake_call_never_prints_its_secret() {
    // Arrange
    let call: WakeCall = command(cancel(OPERATION, WAKE));
    let secret = call.secret.expose_secret().to_owned();

    // Act
    let printed = format!(
        "{call:?} {:?}",
        wait(json!({"waitId": OPERATION, "wakeId": WAKE}))
    );

    // Assert
    assert!(!printed.contains(&secret), "{printed}");
    assert!(printed.contains(SESSION), "{printed}");
}

#[test]
fn wake_call_frames_validate_against_the_published_link_schema() {
    // Arrange
    let schema = serde_json::to_value(schemars::schema_for!(DataFrame)).unwrap();
    let validator = jsonschema::validator_for(&schema).unwrap();
    let command_wire = wire(&frame(WakeCommandRpc::request(Envelope {
        target: organization(),
        body: command(json!({"kind": "list", "limit": 5})),
    })));
    let wait_wire = wire(&frame(WaitWakeFirstFireRpc::request(Envelope {
        target: organization(),
        body: wait(json!({"waitId": OPERATION, "wakeId": WAKE})),
    })));

    // Act and assert: each frame is valid, and the schema refuses a caller on it.
    for valid in [&command_wire, &wait_wire] {
        assert!(validator.is_valid(valid), "{valid}");
        let mut with_caller = valid.clone();
        with_caller["request"]["envelope"]["body"]["caller"] = json!({"kind": "owner"});
        assert!(!validator.is_valid(&with_caller), "{with_caller}");
    }
    let mut marked = command_wire;
    marked["request"]["envelope"]["body"]["input"]["markDelivered"] = json!(true);
    assert!(!validator.is_valid(&marked));
    assert!(decode(&marked).is_err());
}
