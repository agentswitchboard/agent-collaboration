//! Custom ACP `session/request_permission` request wrapper that preserves any
//! raw fields or list entries that `agent-client-protocol-schema`'s
//! `DefaultOnError` / `VecSkipError` dropped or silently truncated during parse.

use agent_client_protocol::schema::v1::{
    RequestPermissionRequest, RequestPermissionResponse, ToolCallContent, ToolCallLocation,
};
use agent_client_protocol::{Error, JsonRpcMessage, JsonRpcRequest, UntypedMessage};
use serde::Serialize;
use serde_json::{Map, Value, json};

/// Incoming `session/request_permission` holding both the typed ACP request
/// and the raw JSON strings of any fields or list entries the protocol schema
/// could not read or silently lost during deserialization.
#[derive(Clone, Debug)]
pub struct IncomingPermissionRequest {
    pub request: RequestPermissionRequest,
    pub unreadable_parts: Vec<String>,
}

impl IncomingPermissionRequest {
    /// Wraps a typed permission request with no unreadable raw parts.
    #[must_use]
    pub const fn from_typed(request: RequestPermissionRequest) -> Self {
        Self {
            request,
            unreadable_parts: Vec::new(),
        }
    }

    /// Parses a raw JSON `session/request_permission` params value into the
    /// typed request plus any unreadable or lossy raw parts.
    pub fn parse_raw(raw: &Value) -> Result<Self, Error> {
        let request = RequestPermissionRequest::parse_message("session/request_permission", raw)?;
        let unreadable_parts = collect_unreadable_parts(raw, &request);
        Ok(Self {
            request,
            unreadable_parts,
        })
    }
}

impl JsonRpcMessage for IncomingPermissionRequest {
    fn matches_method(method: &str) -> bool {
        RequestPermissionRequest::matches_method(method)
    }

    fn method(&self) -> &str {
        self.request.method()
    }

    fn to_untyped_message(&self) -> Result<UntypedMessage, Error> {
        self.request.to_untyped_message()
    }

    fn parse_message(method: &str, params: &impl Serialize) -> Result<Self, Error> {
        if !Self::matches_method(method) {
            return Err(Error::method_not_found());
        }
        let raw = serde_json::to_value(params).map_err(|_| Error::invalid_params())?;
        let request = RequestPermissionRequest::parse_message(method, &raw)?;
        let unreadable_parts = collect_unreadable_parts(&raw, &request);
        Ok(Self {
            request,
            unreadable_parts,
        })
    }
}

impl JsonRpcRequest for IncomingPermissionRequest {
    type Response = RequestPermissionResponse;
}

fn collect_unreadable_parts(raw: &Value, typed: &RequestPermissionRequest) -> Vec<String> {
    let Some(tool_call) = raw.get("toolCall").and_then(Value::as_object) else {
        return Vec::new();
    };
    let fields = &typed.tool_call.fields;
    let mut parts = Vec::new();

    check_scalar_field(
        tool_call,
        "title",
        fields.title.as_deref().map(|v| Value::String(v.to_owned())),
        &mut parts,
    );
    check_scalar_field(
        tool_call,
        "name",
        fields.name.as_deref().map(|v| Value::String(v.to_owned())),
        &mut parts,
    );
    check_scalar_field(
        tool_call,
        "kind",
        fields.kind.and_then(|kind| serde_json::to_value(kind).ok()),
        &mut parts,
    );

    if let Some(raw_content) = tool_call.get("content").filter(|value| !value.is_null()) {
        match raw_content {
            Value::Array(items) => {
                for item in items {
                    if content_entry_lost_data(item) {
                        push_raw_entry(item, true, &mut parts);
                    }
                }
            }
            other => push_raw_field("content", other, true, &mut parts),
        }
    }

    if let Some(raw_locations) = tool_call.get("locations").filter(|value| !value.is_null()) {
        match raw_locations {
            Value::Array(items) => {
                for item in items {
                    if location_entry_lost_data(item) {
                        push_raw_entry(item, false, &mut parts);
                    }
                }
            }
            other => push_raw_field("locations", other, false, &mut parts),
        }
    }

    let raw_input = tool_call.get("rawInput");
    for (key, raw_value) in tool_call {
        if raw_value.is_null() || is_known_tool_call_member(key, raw_value, raw_input) {
            continue;
        }
        push_raw_field(key, raw_value, false, &mut parts);
    }

    parts
}

fn is_known_tool_call_member(key: &str, value: &Value, raw_input: Option<&Value>) -> bool {
    if matches!(
        key,
        "title"
            | "name"
            | "kind"
            | "content"
            | "locations"
            | "rawInput"
            | "toolCallId"
            | "status"
            | "rawOutput"
            | "_meta"
            | "annotations"
    ) {
        return true;
    }
    if key == "sessionUpdate" && matches!(value.as_str(), Some("tool_call" | "tool_call_update")) {
        return true;
    }
    raw_input.is_some_and(|input| input == value)
}

fn check_scalar_field(
    tool_call: &Map<String, Value>,
    field_name: &str,
    roundtrip: Option<Value>,
    parts: &mut Vec<String>,
) {
    let Some(raw_value) = tool_call.get(field_name).filter(|value| !value.is_null()) else {
        return;
    };
    let matches = roundtrip
        .as_ref()
        .is_some_and(|rt| !raw_lost_data(raw_value, rt));
    if !matches {
        push_raw_field(field_name, raw_value, false, parts);
    }
}

fn content_entry_lost_data(raw_item: &Value) -> bool {
    let Ok(parsed) = serde_json::from_value::<ToolCallContent>(raw_item.clone()) else {
        return true;
    };
    let Ok(roundtrip) = serde_json::to_value(&parsed) else {
        return true;
    };
    raw_lost_data(raw_item, &roundtrip)
}

fn location_entry_lost_data(raw_item: &Value) -> bool {
    let Ok(parsed) = serde_json::from_value::<ToolCallLocation>(raw_item.clone()) else {
        return true;
    };
    let Ok(roundtrip) = serde_json::to_value(&parsed) else {
        return true;
    };
    raw_lost_data(raw_item, &roundtrip)
}

/// Returns `true` when any non-null member of `raw` (other than `_meta` and
/// `annotations`) is missing from or differs in `roundtrip`.
fn raw_lost_data(raw: &Value, roundtrip: &Value) -> bool {
    match (raw, roundtrip) {
        (Value::Object(raw_map), Value::Object(rt_map)) => raw_map.iter().any(|(key, raw_val)| {
            if raw_val.is_null() || key == "_meta" || key == "annotations" {
                return false;
            }
            match rt_map.get(key) {
                None => true,
                Some(rt_val) => raw_lost_data(raw_val, rt_val),
            }
        }),
        (Value::Array(raw_arr), Value::Array(rt_arr)) => {
            raw_arr.len() != rt_arr.len()
                || raw_arr
                    .iter()
                    .zip(rt_arr.iter())
                    .any(|(r, t)| raw_lost_data(r, t))
        }
        _ => raw != roundtrip,
    }
}

/// Estimates decoded byte length for a base64 attachment payload (padded or
/// unpadded) without allocating a copy of the media bytes.
pub(super) fn decoded_base64_bytes(encoded: &str) -> u64 {
    let unpadded = encoded
        .bytes()
        .filter(|byte| !byte.is_ascii_whitespace() && *byte != b'=')
        .count();
    let bytes = unpadded.saturating_mul(3) / 4;
    u64::try_from(bytes).unwrap_or(u64::MAX)
}

/// Removes provider-local `terminalId` fields (R13) and, inside content blocks,
/// replaces string `data` on `image`/`audio` objects and string `blob` on the
/// `resource` object of a `resource` block with their decoded byte size.
fn sanitize_raw_value(value: &Value, redact_media: bool, in_resource_body: bool) -> Value {
    match value {
        Value::Object(map) => {
            let object_type = map.get("type").and_then(Value::as_str);
            let is_image_or_audio = redact_media && matches!(object_type, Some("image" | "audio"));
            let is_resource_wrapper = redact_media && object_type == Some("resource");
            Value::Object(
                map.iter()
                    .filter(|(key, _)| key.as_str() != "terminalId")
                    .map(|(key, val)| {
                        let sanitized = if is_image_or_audio
                            && key.as_str() == "data"
                            && let Some(encoded) = val.as_str()
                        {
                            Value::String(format!("{} bytes", decoded_base64_bytes(encoded)))
                        } else if in_resource_body
                            && key.as_str() == "blob"
                            && let Some(encoded) = val.as_str()
                        {
                            Value::String(format!("{} bytes", decoded_base64_bytes(encoded)))
                        } else {
                            let child_in_resource =
                                is_resource_wrapper && key.as_str() == "resource";
                            sanitize_raw_value(val, redact_media, child_in_resource)
                        };
                        (key.clone(), sanitized)
                    })
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| sanitize_raw_value(item, redact_media, false))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn push_raw_entry(raw_item: &Value, redact_media: bool, parts: &mut Vec<String>) {
    let sanitized = sanitize_raw_value(raw_item, redact_media, false);
    if let Ok(encoded) = serde_json::to_string(&sanitized) {
        parts.push(encoded);
    }
}

fn push_raw_field(
    field_name: &str,
    raw_value: &Value,
    redact_media: bool,
    parts: &mut Vec<String>,
) {
    let sanitized = sanitize_raw_value(raw_value, redact_media, false);
    if let Ok(encoded) = serde_json::to_string(&json!({ field_name: sanitized })) {
        parts.push(encoded);
    }
}

#[cfg(test)]
#[path = "incoming_permission_test.rs"]
mod tests;
