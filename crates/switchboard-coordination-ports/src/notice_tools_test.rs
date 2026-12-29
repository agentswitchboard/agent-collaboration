use hegel::generators as gs;
use serde_json::{Value, json};

use super::{
    LinkToolArguments, NoticeCadence, NoticeCadenceSetArguments, RemovedField, notice_cadence_words,
};

const CADENCES: [NoticeCadence; 3] = [NoticeCadence::M10, NoticeCadence::M25, NoticeCadence::M55];

fn draw_cadence(case: &hegel::TestCase) -> NoticeCadence {
    CADENCES[case.draw(gs::integers::<usize>().min_value(0).max_value(2))]
}

/// A caller's request ID, or none; a UUIDv7 with a drawn tail.
fn draw_request_id(case: &hegel::TestCase) -> Option<String> {
    case.draw(gs::booleans()).then(|| {
        let tail = case.draw(
            gs::integers::<u64>()
                .min_value(0)
                .max_value(0xffff_ffff_ffff),
        );
        format!("019f0000-0000-7000-8000-{tail:012x}")
    })
}

fn input(cadence: &str, request_id: Option<&str>) -> Value {
    let mut value = json!({"callerSessionId": "fixture-caller", "cadence": cadence});
    if let Some(request_id) = request_id {
        value["requestId"] = json!(request_id);
    }
    value
}

#[hegel::test(test_cases = 100)]
fn every_cadence_and_request_id_decodes_to_the_same_arguments_and_back(case: hegel::TestCase) {
    // Arrange
    let cadence = draw_cadence(&case);
    let request_id = draw_request_id(&case);
    let (name, _) = notice_cadence_words(cadence);

    // Act
    let decoded: NoticeCadenceSetArguments =
        serde_json::from_value(input(name, request_id.as_deref())).unwrap();
    let encoded = serde_json::to_value(&decoded).unwrap();

    // Assert
    assert_eq!(decoded.cadence, cadence);
    assert_eq!(decoded.caller_session_id.as_str(), "fixture-caller");
    assert_eq!(
        decoded.request_id.as_ref().map(ToString::to_string),
        request_id
    );
    assert_eq!(
        serde_json::from_value::<NoticeCadenceSetArguments>(encoded).unwrap(),
        decoded
    );
}

#[hegel::test(test_cases = 100)]
fn a_cadence_outside_the_three_is_refused(case: hegel::TestCase) {
    // Arrange
    let text = case.draw(gs::text().min_size(0).max_size(8));
    if ["m10", "m15", "m25", "m55"].contains(&text.as_str()) {
        return;
    }

    // Act
    let decoded = serde_json::from_value::<NoticeCadenceSetArguments>(input(&text, None));

    // Assert
    assert!(decoded.is_err(), "cadence {text:?} must be refused");
}

#[test]
fn a_missing_caller_an_unknown_field_or_a_uuidv4_request_id_is_refused() {
    let mut no_caller = input("m10", None);
    no_caller.as_object_mut().unwrap().remove("callerSessionId");
    let mut unknown = input("m10", None);
    unknown["workspaceId"] = json!("019f0000-0000-7000-8000-000000000001");
    for refused in [
        no_caller,
        unknown,
        input("m10", Some("00000000-0000-4000-8000-000000000002")),
        input("M10", None),
    ] {
        assert!(
            serde_json::from_value::<NoticeCadenceSetArguments>(refused.clone()).is_err(),
            "{refused}"
        );
    }
}

#[test]
fn protocol_version_and_acting_for_are_refused_by_name() {
    for (name, field) in [
        ("protocolVersion", RemovedField::ProtocolVersion),
        ("actingFor", RemovedField::ActingFor),
    ] {
        let mut value = input("m25", None);
        value[name] = json!("anything");
        assert!(serde_json::from_value::<NoticeCadenceSetArguments>(value.clone()).is_err());
        assert_eq!(
            NoticeCadenceSetArguments::removed_input(&value),
            Some(field)
        );
    }
    assert_eq!(
        NoticeCadenceSetArguments::removed_input(&input("m25", None)),
        None
    );
}

#[test]
fn the_advertised_schema_names_exactly_three_cadences_and_requires_the_caller() {
    let schema = serde_json::to_value(schemars::schema_for!(NoticeCadenceSetArguments)).unwrap();
    let required: Vec<&str> = schema["required"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert_eq!(required, ["callerSessionId", "cadence"]);
    assert_eq!(schema["additionalProperties"], json!(false));
    let text = schema.to_string();
    for cadence in ["m10", "m25", "m55"] {
        assert!(text.contains(cadence), "{cadence} in {text}");
    }
}
