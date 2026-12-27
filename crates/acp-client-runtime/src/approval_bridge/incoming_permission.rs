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
                        push_raw_entry(item, &mut parts);
                    }
                }
            }
            other => push_raw_field("content", other, &mut parts),
        }
    }

    if let Some(raw_locations) = tool_call.get("locations").filter(|value| !value.is_null()) {
        match raw_locations {
            Value::Array(items) => {
                for item in items {
                    if location_entry_lost_data(item) {
                        push_raw_entry(item, &mut parts);
                    }
                }
            }
            other => push_raw_field("locations", other, &mut parts),
        }
    }

    parts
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
        push_raw_field(field_name, raw_value, parts);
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

/// Removes provider-local `terminalId` fields before showing any raw entry to
/// a person (R13).
fn strip_terminal_id(value: &Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.iter()
                .filter(|(key, _)| key.as_str() != "terminalId")
                .map(|(key, val)| (key.clone(), strip_terminal_id(val)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.iter().map(strip_terminal_id).collect()),
        other => other.clone(),
    }
}

fn push_raw_entry(raw_item: &Value, parts: &mut Vec<String>) {
    let sanitized = strip_terminal_id(raw_item);
    if let Ok(encoded) = serde_json::to_string(&sanitized) {
        parts.push(encoded);
    }
}

fn push_raw_field(field_name: &str, raw_value: &Value, parts: &mut Vec<String>) {
    let sanitized = strip_terminal_id(raw_value);
    if let Ok(encoded) = serde_json::to_string(&json!({ field_name: sanitized })) {
        parts.push(encoded);
    }
}

#[cfg(test)]
#[path = "incoming_permission_test.rs"]
mod tests;
