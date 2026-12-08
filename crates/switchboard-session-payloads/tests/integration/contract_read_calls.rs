//! Every published read-call example satisfies its published schema, and every published
//! read-call refusal is refused by it or names the manifest limitation that says why not.
//!
//! `switchboard-session-calls` owns those types and writes their files here after reading
//! each example back with its Rust type and checking each refusal against its strict reader.
//! This crate holds the schema validator, so it closes the loop from the files alone.

use serde_json::Value;

use super::{
    contract_artifacts::read_contract_file,
    contract_manifest::{
        CALL_ROOTS, CALL_ROOTS_WITH_REFUSALS, EMPTY_PAGE_EDGES_EXCEPTION,
        PAGE_ITEM_PLACES_EXCEPTION, REVISION, manifest,
    },
    contract_schema::contract_validator,
};

fn rows(file: &Value) -> &[Value] {
    file.get("examples").and_then(Value::as_array).unwrap()
}

#[test]
fn every_read_call_example_satisfies_its_published_schema() {
    for root in CALL_ROOTS {
        let schema = read_contract_file(&format!("{root}.schema.json"));
        let validator = contract_validator(&schema);
        let fixtures = read_contract_file(&format!("{root}.fixtures.json"));
        assert_eq!(
            fixtures.get("revision").and_then(Value::as_str),
            Some(REVISION)
        );
        assert!(!rows(&fixtures).is_empty(), "{root}: has examples");
        for example in rows(&fixtures) {
            let name = example.get("name").and_then(Value::as_str).unwrap();
            let value = example.get("value").unwrap();
            let errors = validator
                .iter_errors(value)
                .map(|error| error.to_string())
                .collect::<Vec<_>>();
            assert!(errors.is_empty(), "{root} {name}: {errors:?}");
        }
    }
}

// A refusal the schema can express is refused by it. One it cannot names a manifest
// limitation, and the schema must still accept it, so the recorded gap stays true.
#[test]
fn every_published_read_call_refusal_is_refused_by_its_schema_or_names_its_limit() {
    let limitations = manifest()
        .get("plainValidatorLimitations")
        .and_then(Value::as_array)
        .unwrap()
        .iter()
        .map(|limit| {
            limit
                .get("rule")
                .and_then(Value::as_str)
                .unwrap()
                .to_owned()
        })
        .collect::<Vec<_>>();
    let mut named_exceptions = Vec::new();
    for root in CALL_ROOTS_WITH_REFUSALS {
        let validator = contract_validator(&read_contract_file(&format!("{root}.schema.json")));
        let negatives = read_contract_file(&format!("{root}.negatives.json"));
        assert!(!rows(&negatives).is_empty(), "{root}: has refusals");
        for refusal in rows(&negatives) {
            let name = refusal.get("name").and_then(Value::as_str).unwrap();
            assert_eq!(refusal.get("root").and_then(Value::as_str), Some(root));
            // A reader position depends on key order, which Cargo feature unification can
            // change, so a published reason must not carry one.
            let reason = refusal.get("reason").and_then(Value::as_str).unwrap();
            assert!(
                !reason.contains(" at line "),
                "{root} {name}: reason carries a reader position: {reason}"
            );
            let input = refusal.get("input").unwrap();
            let exception = refusal.get("schemaException").and_then(Value::as_str);
            assert_eq!(
                refusal.get("schemaExpressible"),
                Some(&Value::Bool(exception.is_none())),
                "{root} {name}"
            );
            if let Some(exception) = exception {
                assert!(
                    limitations.iter().any(|rule| rule == exception),
                    "{root} {name}: {exception} is not a manifest limitation"
                );
                assert!(
                    validator.is_valid(input),
                    "{root} {name}: the schema now refuses it; drop {exception}"
                );
                named_exceptions.push(exception.to_owned());
            } else {
                assert!(
                    !validator.is_valid(input),
                    "{root} {name}: schema accepted it"
                );
            }
        }
    }
    assert_eq!(
        named_exceptions,
        [PAGE_ITEM_PLACES_EXCEPTION, EMPTY_PAGE_EDGES_EXCEPTION],
        "the page rules a plain validator cannot express each have a published refusal"
    );
}

#[test]
fn a_position_above_two_to_the_fifty_three_is_exact_decimal_text_in_the_contract() {
    let fixtures = read_contract_file("FollowEnd.fixtures.json");
    let example = rows(&fixtures)
        .iter()
        .find(|row| {
            row.get("name").and_then(Value::as_str)
                == Some("ended-cancelled-in-memory-position-above-2-53")
        })
        .unwrap();
    assert_eq!(
        example.pointer("/value/lastPosition/event"),
        Some(&Value::String("9007199254740993".to_owned())),
        "a JSON number would round to 9007199254740992 in a JavaScript reader"
    );
}
