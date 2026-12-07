use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use switchboard_session_payloads::{AssistantBody, FirstSeenAtMs, Item, SessionEventRecord};

use super::{
    contract_artifacts::replace_field,
    contract_item_fixtures::{assistant_item, file_read_item, money_item, user_item, whole},
    contract_manifest::{
        BOUNDED_TEXT_SIZE_EXCEPTION, FORMAT_VERSION_LEXICAL_EXCEPTION, TIMESTAMP_LEXICAL_EXCEPTION,
    },
    reserved_seams::event_record,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RefusedExample {
    pub name: &'static str,
    pub root: &'static str,
    pub input: Value,
    pub path: String,
    pub reason: String,
    pub schema_expressible: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schema_exception: Option<&'static str>,
}

struct Refusal {
    name: &'static str,
    input: Value,
    path: &'static str,
    reason: &'static str,
    schema_exception: Option<&'static str>,
}

fn changed(
    name: &'static str,
    base: &Value,
    pointer: &str,
    replacement: Value,
    path: &'static str,
    reason: &'static str,
) -> Refusal {
    let mut input = base.clone();
    replace_field(&mut input, pointer, replacement);
    Refusal {
        name,
        input,
        path,
        reason,
        schema_exception: None,
    }
}

fn removed(
    name: &'static str,
    base: &Value,
    object_pointer: &str,
    key: &str,
    path: &'static str,
    reason: &'static str,
) -> Refusal {
    let mut input = base.clone();
    input
        .pointer_mut(object_pointer)
        .and_then(Value::as_object_mut)
        .unwrap()
        .remove(key)
        .unwrap();
    Refusal {
        name,
        input,
        path,
        reason,
        schema_exception: None,
    }
}

impl Refusal {
    fn schema_exception(mut self, rule: &'static str) -> Self {
        self.schema_exception = Some(rule);
        self
    }
}

pub(super) fn refused_items(validator: &jsonschema::Validator) -> Vec<RefusedExample> {
    let item = json!(user_item());
    let file = json!(file_read_item());
    let money = json!(money_item("0.0100", "USD"));
    let message = json!(assistant_item(AssistantBody::Message { text: whole("é") }));
    let text = "/body/body/text";
    let mut refusals = vec![
        changed(
            "order-leading-zero",
            &item,
            "/order",
            json!("007"),
            "order",
            "decimal text has a leading zero",
        ),
        changed(
            "order-overflow",
            &item,
            "/order",
            json!("18446744073709551616"),
            "order",
            "decimal text exceeds the maximum",
        ),
        changed(
            "id-over-utf8-byte-limit",
            &item,
            "/id",
            json!("é".repeat(129)),
            "id",
            "identifier text exceeds 256 bytes",
        ),
        changed(
            "id-control-character",
            &item,
            "/id",
            json!("id\u{0001}"),
            "id",
            "identifier text contains a control character",
        ),
        changed(
            "money-invalid-text",
            &money,
            "/body/body/reading/amount/amount",
            json!("not-money"),
            "body",
            "money amount must be ASCII digits",
        ),
        changed(
            "currency-over-utf8-byte-limit",
            &money,
            "/body/body/reading/amount/currency",
            json!("é".repeat(9)),
            "body",
            "money currency exceeds 16 bytes",
        ),
        changed(
            "line-range-zero-first-line",
            &file,
            "/body/body/call/action/lines/firstLine",
            json!(0),
            "body",
            "firstLine must be at least 1",
        ),
        changed(
            "line-range-zero-line-count",
            &file,
            "/body/body/call/action/lines/lineCount",
            json!(0),
            "body",
            "lineCount must be at least 1",
        ),
        changed(
            "first-seen-over-maximum",
            &item,
            "/firstSeenAtMs",
            json!(FirstSeenAtMs::MAX + 1),
            "firstSeenAtMs",
            "first-seen time exceeds the maximum",
        ),
        changed(
            "first-seen-negative",
            &item,
            "/firstSeenAtMs",
            json!(-1),
            "firstSeenAtMs",
            "expected u64",
        ),
        changed(
            "first-seen-fractional",
            &item,
            "/firstSeenAtMs",
            json!(1.5),
            "firstSeenAtMs",
            "expected u64",
        ),
        changed(
            "first-seen-integral-float-token",
            &item,
            "/firstSeenAtMs",
            json!(1.0),
            "firstSeenAtMs",
            "expected u64",
        )
        .schema_exception(TIMESTAMP_LEXICAL_EXCEPTION),
        removed(
            "first-seen-required",
            &item,
            "",
            "firstSeenAtMs",
            ".",
            "missing field `firstSeenAtMs`",
        ),
        changed(
            "bounded-text-cut-without-full-bytes",
            &message,
            text,
            json!({"text":"é","cut":true}),
            "body",
            "fullBytes is required when cut is true",
        ),
        changed(
            "bounded-text-whole-with-full-bytes",
            &message,
            text,
            json!({"text":"é","cut":false,"fullBytes":"2"}),
            "body",
            "fullBytes is allowed only when cut is true",
        ),
        changed(
            "bounded-text-full-bytes-below-kept-utf8",
            &message,
            text,
            json!({"text":"é","cut":true,"fullBytes":"1"}),
            "body",
            "fullBytes 1 is less than the 2 UTF-8 bytes kept",
        )
        .schema_exception(BOUNDED_TEXT_SIZE_EXCEPTION),
        removed(
            "user-sender-required",
            &item,
            "/body/body",
            "sender",
            "body",
            "missing field `sender`",
        ),
        changed(
            "user-sender-null",
            &item,
            "/body/body/sender",
            Value::Null,
            "body",
            "invalid type: null",
        ),
    ];
    refusals
        .drain(..)
        .map(|refusal| refused::<Item>("Item", refusal, validator))
        .collect()
}

pub(super) fn refused_event_records(validator: &jsonschema::Validator) -> Vec<RefusedExample> {
    let event = json!(event_record(""));
    [
        removed(
            "request-id-required",
            &event,
            "",
            "requestId",
            ".",
            "missing field `requestId`",
        ),
        changed(
            "request-id-null",
            &event,
            "/requestId",
            Value::Null,
            "requestId",
            "invalid type: null",
        ),
        changed(
            "format-version-over-u32",
            &event,
            "/formatVersion",
            json!(u64::from(u32::MAX) + 1),
            "formatVersion",
            "invalid value: integer `4294967296`, expected u32",
        ),
        changed(
            "format-version-integral-float-token",
            &event,
            "/formatVersion",
            json!(1.0),
            "formatVersion",
            "expected u32",
        )
        .schema_exception(FORMAT_VERSION_LEXICAL_EXCEPTION),
    ]
    .into_iter()
    .map(|refusal| refused::<SessionEventRecord>("SessionEventRecord", refusal, validator))
    .collect()
}

fn refused<T: DeserializeOwned + std::fmt::Debug>(
    root: &'static str,
    refusal: Refusal,
    validator: &jsonschema::Validator,
) -> RefusedExample {
    let Refusal {
        name,
        input,
        path: expected_path,
        reason: expected_reason,
        schema_exception,
    } = refusal;
    let wire = serde_json::to_string(&input).unwrap();
    let mut reader = serde_json::Deserializer::from_str(&wire);
    let error = serde_path_to_error::deserialize::<_, T>(&mut reader).unwrap_err();
    let path = error.path().to_string();
    let error_text = error.inner().to_string();
    let reason = error_text
        .rsplit_once(" at line ")
        .map_or(error_text.as_str(), |(message, _)| message);
    assert_eq!(path, expected_path, "{name}: {error}");
    assert!(reason.contains(expected_reason), "{name}: {error}");
    assert_eq!(
        validator.is_valid(&input),
        schema_exception.is_some(),
        "{name}: schema parity"
    );
    RefusedExample {
        name,
        root,
        input,
        path,
        reason: reason.to_owned(),
        schema_expressible: schema_exception.is_none(),
        schema_exception,
    }
}
