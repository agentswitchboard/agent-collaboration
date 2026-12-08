use serde_json::{Value, json};
use switchboard_session_payloads::{AssistantBody, BoundedText, BoundedTextError, Item};

use super::{
    assert_refused,
    contract_artifacts::replace_field,
    contract_item_fixtures::{assistant_item, whole},
    contract_schema::{contract_validator, schema_for},
};

const TEXT: &str = "/body/body/text";

struct Verdicts {
    rust: bool,
    contract_schema: bool,
    plain_schema: bool,
}

fn verdicts(bounded: Value) -> Verdicts {
    let schema = schema_for::<Item>();
    let mut input = json!(assistant_item(AssistantBody::Message {
        text: whole("Hello")
    }));
    replace_field(&mut input, TEXT, bounded);
    let wire = serde_json::to_string(&input).unwrap();
    Verdicts {
        rust: serde_json::from_str::<Item>(&wire).is_ok(),
        contract_schema: contract_validator(&schema).is_valid(&input),
        plain_schema: jsonschema::validator_for(&schema).unwrap().is_valid(&input),
    }
}

#[test]
fn cut_text_must_carry_a_full_size_no_smaller_than_the_kept_utf8_bytes() {
    // "é" is two UTF-8 bytes: a full size of 1 is impossible, 2 is exact.
    for (case, bounded, rust, schema) in [
        ("whole", json!({"text":"é","cut":false}), true, true),
        (
            "cut at exact size",
            json!({"text":"é","cut":true,"fullBytes":"2"}),
            true,
            true,
        ),
        (
            "cut below kept bytes",
            json!({"text":"é","cut":true,"fullBytes":"1"}),
            false,
            true,
        ),
        (
            "cut without size",
            json!({"text":"é","cut":true}),
            false,
            false,
        ),
        (
            "cut with null size",
            json!({"text":"é","cut":true,"fullBytes":null}),
            false,
            false,
        ),
        (
            "whole with size",
            json!({"text":"é","cut":false,"fullBytes":"2"}),
            false,
            false,
        ),
        (
            "whole with null size",
            json!({"text":"é","cut":false,"fullBytes":null}),
            false,
            false,
        ),
        (
            "noncanonical size",
            json!({"text":"é","cut":true,"fullBytes":"02"}),
            false,
            false,
        ),
        (
            "numeric size",
            json!({"text":"é","cut":true,"fullBytes":2}),
            false,
            false,
        ),
        (
            "extra key",
            json!({"text":"é","cut":false,"marker":true}),
            false,
            false,
        ),
        ("plain string", json!("é"), false, false),
    ] {
        let observed = verdicts(bounded);
        assert_eq!(observed.rust, rust, "{case}: Rust reader");
        assert_eq!(observed.contract_schema, schema, "{case}: contract schema");
        assert_eq!(observed.plain_schema, schema, "{case}: plain schema");
    }
}

#[test]
fn cut_text_readers_name_why_they_refused() {
    let item = serde_json::to_string(&assistant_item(AssistantBody::Message {
        text: whole("é")
    }))
    .unwrap();
    let kept = r#"{"text":"é","cut":false}"#;
    for (replacement, reason) in [
        (
            r#"{"text":"é","cut":true}"#,
            BoundedTextError::CutWithoutFullBytes.to_string(),
        ),
        (
            r#"{"text":"é","cut":false,"fullBytes":"2"}"#,
            BoundedTextError::WholeWithFullBytes.to_string(),
        ),
        (
            r#"{"text":"é","cut":true,"fullBytes":"1"}"#,
            "fullBytes 1 is less than the 2 UTF-8 bytes kept".to_owned(),
        ),
    ] {
        assert_refused::<Item>(&item.replace(kept, replacement), "body", &reason);
    }
}

#[test]
fn cut_constructor_accepts_exactly_the_sizes_the_reader_accepts() {
    for text in ["", "a", "é", "日本語", "mixed é and 🦀", &"x".repeat(1024)] {
        let kept = u64::try_from(text.len()).unwrap();
        for full_bytes in [kept.saturating_sub(1), kept, kept + 1, u64::MAX] {
            let built = BoundedText::cut(text, full_bytes.into());
            let wire = json!({"text": text, "cut": true, "fullBytes": full_bytes.to_string()});
            let read = serde_json::from_value::<BoundedText>(wire.clone());
            let expected = full_bytes >= kept;
            assert_eq!(
                built.is_ok(),
                expected,
                "{text:?} {full_bytes}: constructor"
            );
            assert_eq!(read.is_ok(), expected, "{text:?} {full_bytes}: reader");
            if let (Ok(built), Ok(read)) = (built, read) {
                assert_eq!(built, read);
                assert!(built.is_cut());
                assert_eq!(built.text(), text);
                assert_eq!(built.full_bytes(), Some(full_bytes.into()));
                assert_eq!(serde_json::to_value(&built).unwrap(), wire);
            }
        }
    }
    assert_eq!(
        BoundedText::cut("é", 1.into()),
        Err(BoundedTextError::FullBytesBelowKeptText {
            kept_bytes: 2,
            full_bytes: 1,
        })
    );
    let whole = BoundedText::whole("é");
    assert!(!whole.is_cut());
    assert_eq!(whole.full_bytes(), None);
    assert_eq!(
        serde_json::to_value(&whole).unwrap(),
        json!({"text":"é","cut":false})
    );
}

#[test]
fn every_cuttable_text_field_uses_the_bounded_text_schema() {
    let schema = schema_for::<Item>();
    let bounded_ref = json!({"$ref": "#/$defs/BoundedText"});
    let defs = schema.get("$defs").unwrap();
    for (definition, pointer) in [
        ("ToolCall", "/properties/title"),
        ("ToolCall", "/properties/sourceName"),
        ("FileLocation", "/properties/path"),
        ("FileChange", "/properties/path"),
    ] {
        let field = defs.pointer(&format!("/{definition}{pointer}")).unwrap();
        let text = serde_json::to_string(field).unwrap();
        assert!(
            text.contains("#/$defs/BoundedText"),
            "{definition}{pointer}: {field}"
        );
    }
    for (definition, variant, field) in [
        ("UserBody", "message", "text"),
        ("AssistantBody", "message", "text"),
        ("AssistantBody", "thinking", "text"),
        ("ToolAction", "shell", "command"),
    ] {
        let branches = defs
            .pointer(&format!("/{definition}/oneOf"))
            .and_then(Value::as_array)
            .unwrap();
        let branch = branches
            .iter()
            .find(|branch| branch.pointer("/properties/kind/const") == Some(&json!(variant)))
            .unwrap();
        assert_eq!(
            branch.pointer(&format!("/properties/{field}")),
            Some(&bounded_ref),
            "{definition}.{variant}.{field}"
        );
    }
    let shell = defs
        .pointer("/ToolAction/oneOf")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .find(|branch| branch.pointer("/properties/kind/const") == Some(&json!("shell")))
        .unwrap();
    let folder = serde_json::to_string(shell.pointer("/properties/folder").unwrap()).unwrap();
    assert!(
        folder.contains("#/$defs/BoundedText"),
        "ToolAction.shell.folder: {folder}"
    );
    let bounded = defs.get("BoundedText").unwrap();
    assert_eq!(bounded["required"], json!(["text", "cut"]));
    assert_eq!(bounded["then"], json!({"required": ["fullBytes"]}));
    assert_eq!(bounded["else"], json!({"not": {"required": ["fullBytes"]}}));
}
