use super::{AttachmentGeneration, AttachmentGenerationError, SessionReadAddress};
use crate::{HistoryId, PinId};

const ADDRESS: &str = r#"{"machineId":"01890f2e-7b4c-7cc0-98c4-000000000001","sessionId":"native/thread","attachmentGeneration":9007199254740991}"#;

fn address() -> SessionReadAddress {
    SessionReadAddress {
        machine_id: "01890f2e-7b4c-7cc0-98c4-000000000001".parse().unwrap(),
        session_id: "native/thread".parse().unwrap(),
        attachment_generation: AttachmentGeneration::try_from(AttachmentGeneration::MAX).unwrap(),
    }
}

fn refusal(wire: &str) -> String {
    serde_json::from_str::<SessionReadAddress>(wire)
        .unwrap_err()
        .to_string()
}

#[test]
fn attachment_generation_accepts_exactly_one_to_the_json_safe_maximum() {
    assert_eq!(
        AttachmentGeneration::try_from(1_u64),
        Ok(AttachmentGeneration::INITIAL)
    );
    assert_eq!(AttachmentGeneration::MAX, 2_u64.pow(53) - 1);
    let maximum = AttachmentGeneration::try_from(AttachmentGeneration::MAX).unwrap();
    assert_eq!(maximum.get(), AttachmentGeneration::MAX);
    assert_eq!(maximum.next(), None, "the maximum must not wrap");
    assert_eq!(
        AttachmentGeneration::INITIAL
            .next()
            .map(AttachmentGeneration::get),
        Some(2)
    );

    for (value, error) in [
        (0_u64, AttachmentGenerationError::Zero),
        (
            2_u64.pow(53),
            AttachmentGenerationError::AboveJsonSafeMaximum,
        ),
        (u64::MAX, AttachmentGenerationError::AboveJsonSafeMaximum),
    ] {
        assert_eq!(AttachmentGeneration::try_from(value), Err(error), "{value}");
        let wire = serde_json::from_str::<AttachmentGeneration>(&value.to_string()).unwrap_err();
        assert!(wire.to_string().contains(&error.to_string()), "{wire}");
    }
    assert_eq!(
        AttachmentGeneration::try_from(-1_i64),
        Err(AttachmentGenerationError::Negative)
    );
    assert_eq!(
        AttachmentGeneration::try_from(7_i64).map(AttachmentGeneration::as_i64),
        Ok(7)
    );
}

#[test]
fn attachment_generation_refuses_text_and_fractional_tokens() {
    for wire in [r#""1""#, "1.0", "1e0", "-1", "null"] {
        assert!(
            serde_json::from_str::<AttachmentGeneration>(wire).is_err(),
            "{wire} must be refused"
        );
    }
}

#[test]
fn attachment_generation_schema_states_the_json_safe_range() {
    let mut schema = serde_json::to_value(schemars::schema_for!(AttachmentGeneration)).unwrap();
    let keywords = schema.as_object_mut().unwrap();
    for annotation in ["$schema", "title"] {
        keywords.remove(annotation);
    }
    assert_eq!(
        schema,
        serde_json::json!({"type": "integer", "minimum": 1, "maximum": 9_007_199_254_740_991_u64}),
    );
}

#[test]
fn session_read_address_reads_and_writes_the_exact_literal() {
    let decoded: SessionReadAddress = serde_json::from_str(ADDRESS).unwrap();
    assert_eq!(decoded, address());
    assert_eq!(serde_json::to_string(&decoded).unwrap(), ADDRESS);
    assert_eq!(decoded.session_ref().session_id.as_str(), "native/thread");
}

#[test]
fn session_read_address_refuses_every_other_shape() {
    let cases: [(String, String); 8] = [
        (
            ADDRESS.replace(r#""sessionId":"#, r#""endpoint":"legacy","sessionId":"#),
            "endpoint".to_owned(),
        ),
        (
            ADDRESS.replace(r#""sessionId":"#, r#""extra":null,"sessionId":"#),
            "extra".to_owned(),
        ),
        (
            ADDRESS.replace(r#","attachmentGeneration":9007199254740991"#, ""),
            "attachmentGeneration".to_owned(),
        ),
        (
            ADDRESS.replace("9007199254740991", "9007199254740992"),
            AttachmentGenerationError::AboveJsonSafeMaximum.to_string(),
        ),
        (
            ADDRESS.replace("9007199254740991", "0"),
            AttachmentGenerationError::Zero.to_string(),
        ),
        (
            ADDRESS.replace("9007199254740991", r#""1""#),
            "expected u64".to_owned(),
        ),
        (
            ADDRESS.replace(
                r#""attachmentGeneration":"#,
                r#""attachmentGeneration":1,"attachmentGeneration":"#,
            ),
            "duplicate field `attachmentGeneration`".to_owned(),
        ),
        (
            r#"["01890f2e-7b4c-7cc0-98c4-000000000001","native/thread",1]"#.to_owned(),
            "a named session read address".to_owned(),
        ),
    ];
    for (wire, named) in cases {
        let message = refusal(&wire);
        assert!(
            message.contains(&named),
            "{wire}: expected {named:?}, got {message}"
        );
    }
}

#[test]
fn history_and_pin_ids_require_canonical_uuid_v7() {
    let canonical = "01890f2e-7b4c-7cc0-98c4-000000000009";
    assert_eq!(canonical.parse::<HistoryId>().unwrap().as_str(), canonical);
    assert_eq!(canonical.parse::<PinId>().unwrap().as_str(), canonical);
    for refused in [
        "01890f2e-7b4c-4cc0-98c4-000000000009",
        "01890F2E-7B4C-7CC0-98C4-000000000009",
        "",
    ] {
        assert!(refused.parse::<HistoryId>().is_err(), "{refused}");
        assert!(refused.parse::<PinId>().is_err(), "{refused}");
    }
}

#[hegel::test(test_cases = 300)]
fn attachment_generation_constructor_agrees_with_the_wire_reader(case: hegel::TestCase) {
    use hegel::generators as gs;
    let value = case.draw(gs::integers::<u64>());
    let constructed = AttachmentGeneration::try_from(value);
    let read = serde_json::from_str::<AttachmentGeneration>(&value.to_string());
    assert_eq!(
        constructed.is_ok(),
        (1..=AttachmentGeneration::MAX).contains(&value)
    );
    assert_eq!(constructed.ok(), read.ok(), "{value}");
    if let Ok(generation) = constructed {
        assert_eq!(
            serde_json::to_string(&generation).unwrap(),
            value.to_string()
        );
    }
}
