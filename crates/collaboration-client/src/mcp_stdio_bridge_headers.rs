//! Project each stdio message onto the HTTP headers checked by rmcp.
//! Its SEP-2243 builder is crate-private. No Router tool schema uses
//! `x-mcp-header`, so there are no `Mcp-Param-*` headers to promote.

use base64::{Engine as _, prelude::BASE64_STANDARD};
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderMap, HeaderValue};
use rmcp::{
    model::ProtocolVersion,
    transport::common::http_header::{BASE64_HEADER_PREFIX, BASE64_HEADER_SUFFIX},
};
use serde_json::Value;

pub(super) fn post_headers(
    message: Option<&Value>,
    initialized_version: Option<HeaderValue>,
) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(
        ACCEPT,
        HeaderValue::from_static("application/json, text/event-stream"),
    );

    let params = message.and_then(|body| body.get("params"));
    let declared = params
        .and_then(|params| params.get("_meta"))
        .and_then(|meta| meta.get("io.modelcontextprotocol/protocolVersion"));
    // A malformed declaration must reach the endpoint without a guessed replacement.
    let version = match declared {
        Some(value) => value.as_str().and_then(|s| HeaderValue::from_str(s).ok()),
        None => initialized_version,
    };
    let Some(version) = version else {
        return headers;
    };
    let standard_headers = version
        .to_str()
        .is_ok_and(|value| value >= ProtocolVersion::STANDARD_HEADERS.as_str());
    headers.insert("mcp-protocol-version", version);
    if !standard_headers {
        return headers;
    }

    let Some(method) = message
        .and_then(|body| body.get("method"))
        .and_then(Value::as_str)
    else {
        return headers;
    };
    if let Ok(value) = HeaderValue::from_str(method) {
        headers.insert("mcp-method", value);
    }
    let field = match method {
        "tools/call" | "prompts/get" => "name",
        "resources/read" | "resources/subscribe" | "resources/unsubscribe" => "uri",
        "tasks/get" | "tasks/update" | "tasks/cancel" => "taskId",
        _ => return headers,
    };
    if let Some(name) = params
        .and_then(|params| params.get(field))
        .and_then(Value::as_str)
        && let Ok(value) = HeaderValue::from_str(&encode_header_value(name))
    {
        headers.insert("mcp-name", value);
    }
    headers
}

fn encode_header_value(value: &str) -> String {
    if value.starts_with(' ')
        || value.ends_with(' ')
        || value.bytes().any(|byte| !(0x20..=0x7e).contains(&byte))
        || (value.starts_with(BASE64_HEADER_PREFIX) && value.ends_with(BASE64_HEADER_SUFFIX))
    {
        let encoded = BASE64_STANDARD.encode(value);
        format!("{BASE64_HEADER_PREFIX}{encoded}{BASE64_HEADER_SUFFIX}")
    } else {
        value.to_owned()
    }
}

#[cfg(test)]
#[path = "mcp_stdio_bridge_headers_test.rs"]
mod tests;
