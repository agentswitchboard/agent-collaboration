use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use switchboard_session_payloads::{
    Item, SessionEventEncoding, SessionEventPayload, SessionEventRecord,
};

use super::{
    assert_refused,
    contract_item_fixtures::user_item,
    contract_schema::{contract_validator, schema_for},
};

pub(super) const MADE_UP_REQUEST_ID: &str = "01890f2e-7b4c-7cc0-98c4-0000000000aa";

pub(super) fn event_record(request_id: &str) -> SessionEventRecord {
    SessionEventRecord {
        format_version: 1,
        encoding: SessionEventEncoding::PlainJson,
        request_id: request_id.into(),
        payload: SessionEventPayload::Item {
            item: Box::new(user_item()),
        },
    }
}

fn assert_parity<T: DeserializeOwned + schemars::JsonSchema>(
    root: &str,
    input: &Value,
    accepted: bool,
) {
    let wire = serde_json::to_string(input).unwrap();
    assert_eq!(
        serde_json::from_str::<T>(&wire).is_ok(),
        accepted,
        "{root} Rust reader: {wire}"
    );
    assert_eq!(
        contract_validator(&schema_for::<T>()).is_valid(input),
        accepted,
        "{root} schema: {wire}"
    );
}

#[test]
fn a_user_message_always_names_its_sender_which_may_be_empty() {
    let base = json!(user_item());
    let body = "/body/body";
    for (case, sender, accepted) in [
        ("empty", Some(json!("")), true),
        ("filled", Some(json!("fixture-sender")), true),
        ("null", Some(Value::Null), false),
        ("number", Some(json!(7)), false),
        ("missing", None, false),
    ] {
        let mut input = base.clone();
        let message = input.pointer_mut(body).unwrap().as_object_mut().unwrap();
        match sender {
            Some(sender) => message.insert("sender".into(), sender),
            None => message.remove("sender"),
        };
        assert_parity::<Item>(&format!("Item sender {case}"), &input, accepted);
    }
    let wire = serde_json::to_string(&user_item()).unwrap();
    assert_refused::<Item>(
        &wire.replace(r#","sender":"""#, ""),
        "body",
        "missing field `sender`",
    );
    assert_refused::<Item>(
        &wire.replace(r#""sender":"""#, r#""sender":null"#),
        "body",
        "invalid type: null",
    );
}

#[test]
fn every_event_names_its_causing_request_which_is_empty_in_m3() {
    for request_id in ["", MADE_UP_REQUEST_ID] {
        let record = event_record(request_id);
        let encoded = json!(record);
        assert_eq!(encoded["requestId"], json!(request_id));
        assert_parity::<SessionEventRecord>("event", &encoded, true);
        assert_eq!(
            serde_json::from_value::<SessionEventRecord>(encoded).unwrap(),
            record
        );
    }
    let base = json!(event_record(""));
    for (case, request_id) in [
        ("null", Some(Value::Null)),
        ("number", Some(json!(7))),
        ("missing", None),
    ] {
        let mut input = base.clone();
        let object = input.as_object_mut().unwrap();
        match request_id {
            Some(value) => object.insert("requestId".into(), value),
            None => object.remove("requestId"),
        };
        assert_parity::<SessionEventRecord>(&format!("event requestId {case}"), &input, false);
    }
    let wire = serde_json::to_string(&event_record("")).unwrap();
    assert_refused::<SessionEventRecord>(
        &wire.replace(r#""requestId":"","#, ""),
        ".",
        "missing field `requestId`",
    );
    assert_refused::<SessionEventRecord>(
        &wire.replace(r#""requestId":"""#, r#""requestId":null"#),
        "requestId",
        "invalid type: null",
    );
}

#[test]
fn the_request_id_belongs_to_the_event_not_the_item() {
    let item_schema = serde_json::to_string(&schema_for::<Item>()).unwrap();
    assert!(!item_schema.contains("requestId"), "{item_schema}");
    let wire = serde_json::to_string(&user_item()).unwrap();
    assert_refused::<Item>(
        &wire.replace(r#""id":"#, r#""requestId":"","id":"#),
        "requestId",
        "unknown field `requestId`",
    );
}

#[test]
fn an_event_names_its_format_and_encoding_and_refuses_unknown_encodings() {
    let encoded = json!(event_record(""));
    assert_eq!(encoded["formatVersion"], json!(1));
    assert_eq!(encoded["encoding"], json!("plainJson"));
    let mut unknown = encoded.clone();
    unknown["encoding"] = json!("zstd");
    assert_parity::<SessionEventRecord>("unknown encoding", &unknown, false);
    let mut missing = encoded;
    missing.as_object_mut().unwrap().remove("formatVersion");
    assert_parity::<SessionEventRecord>("missing format version", &missing, false);
}

#[test]
fn the_format_version_schema_has_the_readers_u32_range_for_a_plain_validator() {
    let schema = schema_for::<SessionEventRecord>();
    let field = schema.pointer("/properties/formatVersion").unwrap();
    assert_eq!(field["type"], json!("integer"));
    assert_eq!(field["minimum"], json!(0));
    assert_eq!(field["maximum"], json!(u32::MAX));
    let plain = jsonschema::validator_for(&schema).unwrap();
    let base = json!(event_record(""));
    for (case, token, rust, plain_schema) in [
        ("zero", "0", true, true),
        ("u32 maximum", "4294967295", true, true),
        ("one past u32 maximum", "4294967296", false, false),
        ("negative", "-1", false, false),
        ("fractional", "1.5", false, false),
        // Integral float tokens are the declared event-format-version-integer-token limitation.
        ("integral float", "1.0", false, true),
        ("integral exponent", "1e0", false, true),
    ] {
        let wire = serde_json::to_string(&base).unwrap().replace(
            r#""formatVersion":1"#,
            &format!(r#""formatVersion":{token}"#),
        );
        assert_eq!(
            serde_json::from_str::<SessionEventRecord>(&wire).is_ok(),
            rust,
            "{case}: Rust reader"
        );
        let parsed: Value = serde_json::from_str(&wire).unwrap();
        assert_eq!(
            plain.is_valid(&parsed),
            plain_schema,
            "{case}: plain schema"
        );
        assert_eq!(
            contract_validator(&schema).is_valid(&parsed),
            plain_schema,
            "{case}: contract schema"
        );
    }
}
