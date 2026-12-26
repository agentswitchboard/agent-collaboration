//! Reads the Portal's answer to one request: one JSON body, or a stream of events whose last
//! one is the response.

use serde_json::{Map, Value};

/// The largest single message the relay carries, as the stdio bridge does.
pub(crate) const MESSAGE_LIMIT: usize = 16 * 1024 * 1024;

/// The Portal's code for a caller it did not take. Nothing was started then.
const CALLER_REFUSED: i64 = -32014;

/// A message larger than `MESSAGE_LIMIT`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct MessageTooLarge;

/// Splits an event stream into the data of its events, however the bytes arrive.
#[derive(Default)]
pub(crate) struct EventReader {
    line: Vec<u8>,
    data: Vec<u8>,
    has_data: bool,
}

impl EventReader {
    /// Takes the next bytes and returns the data of every event they complete.
    pub(crate) fn push(&mut self, bytes: &[u8]) -> Result<Vec<Vec<u8>>, MessageTooLarge> {
        let mut events = Vec::new();
        for part in bytes.split_inclusive(|byte| *byte == b'\n') {
            self.line.extend_from_slice(part);
            if self.line.len() + self.data.len() > MESSAGE_LIMIT {
                return Err(MessageTooLarge);
            }
            if self.line.last() != Some(&b'\n') {
                continue;
            }
            self.line.pop();
            if self.line.last() == Some(&b'\r') {
                self.line.pop();
            }
            if self.line.is_empty() {
                if std::mem::take(&mut self.has_data) {
                    events.push(std::mem::take(&mut self.data));
                }
            } else if let Some(value) = self.line.strip_prefix(b"data:") {
                if std::mem::replace(&mut self.has_data, true) {
                    self.data.push(b'\n');
                }
                self.data
                    .extend_from_slice(value.strip_prefix(b" ").unwrap_or(value));
            }
            self.line.clear();
        }
        Ok(events)
    }
}

/// What one JSON-RPC message of the Portal is to the request under `id`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PortalMessage {
    Progress(Value),
    Response(Map<String, Value>),
    CallerRefused,
    /// Nothing the program is waiting for.
    Other,
}

pub(crate) fn classify(bytes: &[u8], id: &Value) -> PortalMessage {
    let Ok(Value::Object(message)) = serde_json::from_slice(bytes) else {
        return PortalMessage::Other;
    };
    match message.get("method") {
        Some(method) if method == "notifications/progress" => {
            return PortalMessage::Progress(Value::Object(message));
        }
        Some(_) => return PortalMessage::Other,
        None => {}
    }
    // An error that arose before the request's id was read has a null id or none.
    let answers = match message.get("id") {
        Some(named) => named == id || (named.is_null() && message.contains_key("error")),
        None => message.contains_key("error"),
    };
    let is_response = message
        .get("jsonrpc")
        .is_some_and(|version| version == "2.0")
        && (message.contains_key("result") || message.contains_key("error"));
    if !answers || !is_response {
        return PortalMessage::Other;
    }
    let refused = message
        .get("error")
        .and_then(|error| error.get("code"))
        .is_some_and(|code| code == CALLER_REFUSED);
    if refused {
        PortalMessage::CallerRefused
    } else {
        PortalMessage::Response(message)
    }
}

#[cfg(test)]
#[path = "portal_reply_test.rs"]
mod tests;
