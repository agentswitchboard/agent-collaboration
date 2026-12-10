#![expect(
    clippy::panic,
    reason = "The generator stops on a schema it cannot translate rather than drop a rule from the published types."
)]
//! The TypeScript types for the session read contract, generated from its published schemas.
//!
//! The read crates may not depend on a TypeScript exporter, so the types come from the
//! schemas the Rust types produce. Every definition shared by several roots must be the same
//! in each, and a schema keyword the generator does not translate stops it rather than
//! being dropped. Rules a type cannot carry (patterns, lengths, numeric ranges) stay in the
//! schema and in the manifest's validator limitations.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::{
    contract_artifacts::{TYPESCRIPT_FILE, read_contract_file},
    contract_manifest::{CALL_ROOTS, REVISION, ROOTS},
};

// Keywords that constrain values a TypeScript type cannot express; the schema keeps them.
const VALUE_RULES: [&str; 9] = [
    "pattern",
    "minLength",
    "maxLength",
    "x-maxUtf8Bytes",
    "minimum",
    "maximum",
    "format",
    "description",
    "title",
];

fn definition_name(reference: &str) -> &str {
    reference
        .strip_prefix("#/$defs/")
        .unwrap_or_else(|| panic!("unsupported reference {reference}"))
}

fn literal(value: &Value) -> String {
    serde_json::to_string(value).unwrap()
}

fn union(parts: Vec<String>) -> String {
    if parts.len() == 1 {
        parts.into_iter().next().unwrap()
    } else {
        format!("({})", parts.join(" | "))
    }
}

fn property_key(name: &str) -> String {
    if name
        .chars()
        .all(|letter| letter.is_ascii_alphanumeric() || letter == '_')
    {
        name.to_owned()
    } else {
        literal(&Value::String(name.to_owned()))
    }
}

fn object_type(schema: &Map<String, Value>, forced: &BTreeMap<String, String>) -> String {
    let required = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|names| names.iter().filter_map(Value::as_str).collect::<Vec<_>>())
        .unwrap_or_default();
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return "Record<string, unknown>".to_owned();
    };
    let fields = properties
        .iter()
        .map(|(name, property)| {
            let optional = if required.contains(&name.as_str()) {
                ""
            } else {
                "?"
            };
            let property_type = forced
                .get(name)
                .cloned()
                .unwrap_or_else(|| type_of(property));
            format!("{}{optional}: {property_type}", property_key(name))
        })
        .collect::<Vec<_>>();
    format!("{{ {} }}", fields.join("; "))
}

// `if: {properties: {flag: {const: true}}}` with `then: {required}` and
// `else: {not: {required}}` is the one conditional the schemas use (`BoundedText`).
fn conditional_object(schema: &Map<String, Value>) -> String {
    let condition = schema
        .get("if")
        .and_then(|value| value.pointer("/properties"))
        .unwrap();
    let (flag, when) = condition.as_object().unwrap().iter().next().unwrap();
    assert_eq!(
        when.get("const"),
        Some(&Value::Bool(true)),
        "only a boolean flag condition is translated"
    );
    let named = |pointer: &str| {
        schema
            .get(if pointer == "then" { "then" } else { "else" })
            .and_then(|branch| {
                if pointer == "then" {
                    branch.get("required")
                } else {
                    branch.pointer("/not/required")
                }
            })
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    let (then_required, else_forbidden) = (named("then"), named("else"));
    let mut when_true = schema.clone();
    let mut required = when_true
        .get("required")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    required.extend(then_required.into_iter().map(Value::String));
    when_true.insert("required".into(), Value::Array(required));
    let mut when_false = schema.clone();
    if let Some(Value::Object(properties)) = when_false.get_mut("properties") {
        for name in &else_forbidden {
            properties.remove(name);
        }
    }
    let forced_true = BTreeMap::from([(flag.clone(), "true".to_owned())]);
    let forced_false = BTreeMap::from([(flag.clone(), "false".to_owned())]);
    union(vec![
        object_type(&when_true, &forced_true),
        object_type(&when_false, &forced_false),
    ])
}

fn type_of(schema: &Value) -> String {
    let Some(schema) = schema.as_object() else {
        return match schema {
            Value::Bool(true) => "unknown".to_owned(),
            Value::Bool(false) => "never".to_owned(),
            other => panic!("unsupported schema {other}"),
        };
    };
    for keyword in schema.keys() {
        let known = VALUE_RULES.contains(&keyword.as_str())
            || [
                "$ref",
                "oneOf",
                "anyOf",
                "const",
                "enum",
                "type",
                "properties",
                "required",
                "additionalProperties",
                "items",
                "not",
                "if",
                "then",
                "else",
            ]
            .contains(&keyword.as_str());
        assert!(
            known,
            "the generator does not translate the schema keyword {keyword:?}"
        );
    }
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        return definition_name(reference).to_owned();
    }
    if let Some(Value::Object(forbidden)) = schema.get("not") {
        assert!(forbidden.is_empty(), "only `not: {{}}` is translated");
        return "never".to_owned();
    }
    if let Some(constant) = schema.get("const") {
        return literal(constant);
    }
    if let Some(Value::Array(values)) = schema.get("enum") {
        return union(values.iter().map(literal).collect());
    }
    for combinator in ["oneOf", "anyOf"] {
        if let Some(Value::Array(choices)) = schema.get(combinator) {
            return union(choices.iter().map(type_of).collect());
        }
    }
    if schema.contains_key("if") {
        return conditional_object(schema);
    }
    match schema.get("type") {
        None => "unknown".to_owned(),
        Some(Value::Array(types)) => union(
            types
                .iter()
                .map(|kind| {
                    let mut single = schema.clone();
                    single.insert("type".into(), kind.clone());
                    type_of(&Value::Object(single))
                })
                .collect(),
        ),
        Some(Value::String(kind)) => match kind.as_str() {
            "string" => "string".to_owned(),
            "integer" | "number" => "number".to_owned(),
            "boolean" => "boolean".to_owned(),
            "null" => "null".to_owned(),
            "array" => format!(
                "Array<{}>",
                schema
                    .get("items")
                    .map_or_else(|| "unknown".to_owned(), type_of)
            ),
            "object" => object_type(schema, &BTreeMap::new()),
            other => panic!("unsupported type {other}"),
        },
        Some(other) => panic!("unsupported type {other}"),
    }
}

fn doc_comment(schema: &Value) -> String {
    schema
        .get("description")
        .and_then(Value::as_str)
        .map(|text| {
            let lines = text
                .lines()
                .map(|line| format!(" * {line}").trim_end().to_owned())
                .collect::<Vec<_>>()
                .join("\n");
            format!("/**\n{lines}\n */\n")
        })
        .unwrap_or_default()
}

// A root schema and the same type named in another root's `$defs` must agree.
fn comparable(schema: &Value) -> Value {
    let mut schema = schema.clone();
    if let Some(object) = schema.as_object_mut() {
        for key in ["$defs", "$schema", "title"] {
            object.remove(key);
        }
    }
    schema
}

pub(super) fn generated_typescript() -> String {
    let mut definitions: BTreeMap<String, Value> = BTreeMap::new();
    let mut add = |name: &str, schema: Value, source: &str| {
        let schema = comparable(&schema);
        if let Some(existing) = definitions.get(name) {
            assert_eq!(existing, &schema, "{name} differs in {source}");
        } else {
            definitions.insert(name.to_owned(), schema);
        }
    };
    for root in ROOTS.into_iter().chain(CALL_ROOTS) {
        let schema = read_contract_file(&format!("{root}.schema.json"));
        for (name, definition) in schema
            .get("$defs")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            add(name, definition.clone(), root);
        }
        add(root, schema, root);
    }
    let body = definitions
        .iter()
        .map(|(name, schema)| {
            format!(
                "{}export type {name} = {};\n",
                doc_comment(schema),
                type_of(schema)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "// Generated from the published schemas of {REVISION}. Do not edit.\n\
         // Regenerate with UPDATE_SESSION_READ_CONTRACT=1 and the switchboard-session-payloads tests.\n\
         // Patterns, lengths and numeric ranges are schema rules a type cannot carry.\n\n{body}"
    )
}

#[test]
fn session_read_typescript_matches_the_published_schemas() {
    let generated = generated_typescript();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("contracts")
        .join(TYPESCRIPT_FILE);
    if std::env::var_os("UPDATE_SESSION_READ_CONTRACT").as_deref()
        == Some(std::ffi::OsStr::new("1"))
    {
        std::fs::write(&path, &generated).unwrap();
    }
    let existing = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        existing == generated,
        "{TYPESCRIPT_FILE}: drift, regenerate with UPDATE_SESSION_READ_CONTRACT=1"
    );
    for root in ROOTS.into_iter().chain(CALL_ROOTS) {
        assert!(
            generated.contains(&format!("export type {root} = ")),
            "{root}: every root has a TypeScript type"
        );
    }
    // A waiting prompt is published with the id and version a queue change names (R58, R72).
    let waiting = generated
        .lines()
        .find(|line| line.starts_with("export type WaitingPromptSummary = "))
        .unwrap_or_default();
    for field in [
        "requestId: ",
        "version: ",
        "order: ",
        "state: ",
        "preview: ",
    ] {
        assert!(
            waiting.contains(field),
            "WaitingPromptSummary names {field}"
        );
    }
    assert!(
        !waiting.contains("never"),
        "a waiting prompt can be written"
    );
}

#[test]
fn the_generator_translates_the_bounded_text_condition_exactly() {
    let schema = serde_json::json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {"cut": {"type": "boolean"}, "fullBytes": {"type": "string"}, "text": {"type": "string"}},
        "required": ["text", "cut"],
        "if": {"properties": {"cut": {"const": true}}},
        "then": {"required": ["fullBytes"]},
        "else": {"not": {"required": ["fullBytes"]}},
    });
    assert_eq!(
        type_of(&schema),
        "({ cut: true; fullBytes: string; text: string } | { cut: false; text: string })"
    );
}

#[test]
#[should_panic(expected = "does not translate the schema keyword \"patternProperties\"")]
fn the_generator_refuses_a_keyword_it_would_drop() {
    let _ = type_of(&serde_json::json!({"type": "object", "patternProperties": {}}));
}
