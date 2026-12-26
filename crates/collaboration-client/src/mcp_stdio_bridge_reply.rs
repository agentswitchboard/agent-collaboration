//! Reads the endpoint's answer to one client request, within
//! `MAX_MESSAGE_BYTES`, and keeps only a JSON-RPC 2.0 response carrying that
//! request's own id; anything else becomes the reason the request fails.

use super::MAX_MESSAGE_BYTES;
use serde_json::Value;
use tokio::sync::mpsc;

/// JSON-RPC's internal error code, for an answer the endpoint did not give.
const INTERNAL_ERROR: i64 = -32603;

/// The id of a JSON-RPC request; notifications and responses have none here.
pub(super) fn request_id(message: &Value) -> Option<Value> {
    message.get("method")?;
    message.get("id").filter(|id| !id.is_null()).cloned()
}

/// A JSON-RPC error answering request `id` for `reason`.
pub(super) fn error_reply(id: Value, reason: &str) -> String {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": INTERNAL_ERROR, "message": reason },
    })
    .to_string()
}

/// The endpoint's response to request `id`, or why there is none.
/// Progress notifications of an event stream go to `lines` as they arrive.
pub(super) async fn read_reply(
    response: reqwest::Response,
    id: &Value,
    lines: &mpsc::Sender<String>,
) -> Result<Value, String> {
    let status = response.status();
    if status.is_redirection() {
        return Err(format!(
            "the Router MCP endpoint answered HTTP {status}; redirects are not followed"
        ));
    }
    let is_event_stream = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|media| media.trim().eq_ignore_ascii_case("text/event-stream"));
    if is_event_stream {
        return match read_events(response, id, lines).await? {
            Some(reply) => Ok(reply),
            None => Err(no_reply(status)),
        };
    }
    let body = bounded_body(response).await?;
    let text = std::str::from_utf8(&body)
        .map_err(|_| "the Router MCP endpoint's reply is not UTF-8".to_owned())?;
    serde_json::from_str::<Value>(text.trim())
        .ok()
        .filter(|message| answers(message, id))
        .ok_or_else(|| no_reply(status))
}

fn no_reply(status: reqwest::StatusCode) -> String {
    format!(
        "the Router MCP endpoint answered HTTP {status} without a JSON-RPC response to this request"
    )
}

/// The response in an event stream. The Router writes each message as one `data:` line.
async fn read_events(
    mut response: reqwest::Response,
    id: &Value,
    lines: &mpsc::Sender<String>,
) -> Result<Option<Value>, String> {
    let mut held = Vec::new();
    loop {
        let chunk = response.chunk().await.map_err(cut_off)?;
        let ended = chunk.is_none();
        for part in chunk
            .as_deref()
            .unwrap_or(b"\n")
            .split_inclusive(|byte| *byte == b'\n')
        {
            if held.len() + part.len() > MAX_MESSAGE_BYTES {
                return Err(too_large());
            }
            held.extend_from_slice(part);
            if held.last() != Some(&b'\n') {
                continue;
            }
            let line = std::mem::take(&mut held);
            let Some(message) = line
                .strip_prefix(b"data:")
                .and_then(|data| serde_json::from_slice::<Value>(data).ok())
            else {
                continue;
            };
            if answers(&message, id) {
                return Ok(Some(message));
            }
            if message.get("method").and_then(Value::as_str) == Some("notifications/progress") {
                // A client that stopped reading ends the bridge, and this wait with it.
                let _read = lines.send(message.to_string()).await;
            }
        }
        if ended {
            return Ok(None);
        }
    }
}

fn too_large() -> String {
    format!("the Router MCP endpoint's reply is larger than {MAX_MESSAGE_BYTES} bytes")
}

fn cut_off(error: reqwest::Error) -> String {
    format!(
        "the Router MCP endpoint's reply was cut off: {}",
        error.without_url()
    )
}

/// Whether `message` is a JSON-RPC 2.0 response to request `id`.
fn answers(message: &Value, id: &Value) -> bool {
    message.get("jsonrpc").and_then(Value::as_str) == Some("2.0")
        && message.get("id") == Some(id)
        && message.get("method").is_none()
        && (message.get("result").is_some() || message.get("error").is_some())
}

/// The response body, refused past `MAX_MESSAGE_BYTES` before it is read
/// whole: by its declared length, then by the bytes that arrive.
async fn bounded_body(mut response: reqwest::Response) -> Result<Vec<u8>, String> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_MESSAGE_BYTES as u64)
    {
        return Err(too_large());
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(cut_off)? {
        if body.len() + chunk.len() > MAX_MESSAGE_BYTES {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}
