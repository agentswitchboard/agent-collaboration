//! Carries one stdio MCP client to one of the Router's HTTP MCP endpoints
//! (D84): for an agent that runs client-supplied stdio MCP servers but has no
//! HTTP MCP transport, such as Antigravity.
//!
//! The Router's endpoints are stateless streamable HTTP with JSON replies, so
//! each newline-delimited JSON-RPC message read from the client is one POST:
//! a request's reply is written back as one line, a notification or a
//! response the client sends is accepted with no reply. Requests run side by
//! side, so a long tool call holds up nothing else. When the endpoint cannot
//! answer a request, the client gets a JSON-RPC error for that request id.
//! The bridge ends when the client closes its input and every request it sent
//! has been answered.

use serde_json::Value;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader};
use tokio::sync::mpsc;

/// The largest message the bridge carries in either direction.
const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;

/// JSON-RPC's internal error code, for an answer the endpoint did not give.
const INTERNAL_ERROR: i64 = -32603;

/// A Router MCP endpoint the bridge may carry a client to: plain HTTP on the
/// loopback interface, the only place the Router serves MCP to its harnesses.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RouterMcpEndpointUrl(reqwest::Url);

/// How the bridge hands the client the tool schemas the endpoint lists.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ToolSchemaPatterns {
    /// As the Router serves them: JSON Schema's ECMA-262 patterns.
    #[default]
    AsServed,
    /// Rewritten for a client that compiles patterns with RE2
    /// (Antigravity; see `re2_schema_patterns`).
    Re2,
}

/// Why the bridge cannot start or keep carrying its client.
#[derive(Debug, thiserror::Error)]
pub enum McpStdioBridgeError {
    #[error("the MCP endpoint URL {0:?} is not an http://127.0.0.1 or http://localhost URL")]
    NotLoopbackHttp(String),
    #[error("the HTTP client could not be built: {0}")]
    Client(#[source] reqwest::Error),
    #[error("reading the client's input failed: {0}")]
    Input(#[source] std::io::Error),
    #[error("writing to the client failed: {0}")]
    Output(#[source] std::io::Error),
    #[error("a client message is larger than {MAX_MESSAGE_BYTES} bytes")]
    MessageTooLarge,
}

impl RouterMcpEndpointUrl {
    /// Accepts only `http://127.0.0.1…` or `http://localhost…`.
    pub fn parse(url: &str) -> Result<Self, McpStdioBridgeError> {
        let parsed = reqwest::Url::parse(url)
            .map_err(|_| McpStdioBridgeError::NotLoopbackHttp(url.into()))?;
        let loopback = matches!(parsed.host_str(), Some("127.0.0.1" | "localhost"));
        if parsed.scheme() != "http" || !loopback || !parsed.username().is_empty() {
            return Err(McpStdioBridgeError::NotLoopbackHttp(url.into()));
        }
        Ok(Self(parsed))
    }
}

/// Carries newline-delimited JSON-RPC from `input` to `endpoint` and its
/// replies to `output`, until `input` ends and every request is answered.
pub async fn run_mcp_stdio_bridge(
    endpoint: RouterMcpEndpointUrl,
    tool_schema_patterns: ToolSchemaPatterns,
    input: impl AsyncRead + Unpin,
    output: impl AsyncWrite + Unpin + Send + 'static,
) -> Result<(), McpStdioBridgeError> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .map_err(McpStdioBridgeError::Client)?;
    let session = Arc::new(BridgeSession {
        client,
        endpoint,
        tool_schema_patterns,
        protocol_version: Mutex::new(None),
    });
    let (lines, writer) = spawn_writer(output);
    let mut input = BufReader::new(input);
    let mut in_flight = tokio::task::JoinSet::new();
    let mut line = String::new();
    loop {
        line.clear();
        match input
            .read_line(&mut line)
            .await
            .map_err(McpStdioBridgeError::Input)?
        {
            0 => break,
            read if read > MAX_MESSAGE_BYTES => return Err(McpStdioBridgeError::MessageTooLarge),
            _ => {}
        }
        let message = line.trim();
        if message.is_empty() {
            continue;
        }
        let session = Arc::clone(&session);
        let lines = lines.clone();
        let message = message.to_owned();
        in_flight.spawn(async move {
            if let Some(reply) = session.forward(&message).await {
                let _writer_gone = lines.send(reply);
            }
        });
        // Reap what has finished, so a long session holds no finished tasks.
        while in_flight.try_join_next().is_some() {}
    }
    while in_flight.join_next().await.is_some() {}
    drop(lines);
    writer
        .await
        .map_err(|error| McpStdioBridgeError::Output(std::io::Error::other(error)))?
}

/// The endpoint one client is carried to, and the protocol version the
/// client and endpoint agreed, sent on every request after `initialize`.
struct BridgeSession {
    client: reqwest::Client,
    endpoint: RouterMcpEndpointUrl,
    tool_schema_patterns: ToolSchemaPatterns,
    protocol_version: Mutex<Option<String>>,
}

impl BridgeSession {
    /// Posts one client message; returns the line to write back, if any.
    async fn forward(&self, message: &str) -> Option<String> {
        let parsed = serde_json::from_str::<Value>(message).ok();
        let request_id = parsed.as_ref().and_then(request_id);
        let method = parsed
            .as_ref()
            .and_then(|value| value.get("method"))
            .and_then(Value::as_str);
        let is_initialize = method == Some("initialize");
        let rewrites_tool_list =
            method == Some("tools/list") && self.tool_schema_patterns == ToolSchemaPatterns::Re2;
        let mut request = self
            .client
            .post(self.endpoint.0.clone())
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .header(
                reqwest::header::ACCEPT,
                "application/json, text/event-stream",
            )
            .body(message.to_owned());
        let version = self
            .protocol_version
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if let Some(version) = version {
            request = request.header("MCP-Protocol-Version", version);
        }
        let reply = match request.send().await {
            Ok(response) => read_reply(response).await,
            Err(error) => Err(format!("the Router MCP endpoint is unreachable: {error}")),
        };
        match (reply, request_id) {
            (Ok(Some(body)), _) => {
                if is_initialize {
                    self.remember_protocol_version(&body);
                }
                if rewrites_tool_list {
                    return Some(rewritten_tool_list(body));
                }
                Some(body)
            }
            (Ok(None), Some(id)) => Some(error_reply(
                id,
                "the Router MCP endpoint answered a request with no reply",
            )),
            (Err(reason), Some(id)) => Some(error_reply(id, &reason)),
            (Ok(None) | Err(_), None) => None,
        }
    }

    fn remember_protocol_version(&self, reply: &str) {
        let version = serde_json::from_str::<Value>(reply).ok().and_then(|value| {
            value
                .pointer("/result/protocolVersion")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
        if let Some(version) = version {
            *self
                .protocol_version
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(version);
        }
    }
}

/// A `tools/list` reply with its schema patterns in their RE2 forms.
fn rewritten_tool_list(body: String) -> String {
    match serde_json::from_str::<Value>(&body) {
        Ok(mut reply) => {
            crate::re2_schema_patterns::rewrite_tool_list_patterns(&mut reply);
            reply.to_string()
        }
        Err(_) => body,
    }
}

/// The endpoint's answer as one compact JSON line, `None` for an accepted
/// message with no reply, or why it gave no usable answer.
async fn read_reply(response: reqwest::Response) -> Result<Option<String>, String> {
    let status = response.status();
    let is_event_stream = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/event-stream"));
    let body = response
        .bytes()
        .await
        .map_err(|error| format!("the Router MCP endpoint's reply was cut off: {error}"))?;
    if body.iter().all(u8::is_ascii_whitespace) {
        return if status.is_success() {
            Ok(None)
        } else {
            Err(format!("the Router MCP endpoint answered HTTP {status}"))
        };
    }
    let text = std::str::from_utf8(&body)
        .map_err(|_| "the Router MCP endpoint's reply is not UTF-8".to_owned())?;
    let json = if is_event_stream {
        last_event_data(text)
            .ok_or_else(|| "the Router MCP endpoint's event stream carried no message".to_owned())?
    } else {
        text.trim()
    };
    match serde_json::from_str::<Value>(json) {
        Ok(value) if value.get("jsonrpc").is_some() || value.is_array() => {
            Ok(Some(value.to_string()))
        }
        _ => Err(format!(
            "the Router MCP endpoint answered HTTP {status} without a JSON-RPC message"
        )),
    }
}

/// The data of the last event in an event-stream body: the reply, after any
/// progress the endpoint sent first.
fn last_event_data(stream: &str) -> Option<&str> {
    stream
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(str::trim)
        .rfind(|data| !data.is_empty())
}

/// The id of a JSON-RPC request; notifications and responses have none here.
fn request_id(message: &Value) -> Option<Value> {
    message.get("method")?;
    message.get("id").filter(|id| !id.is_null()).cloned()
}

fn error_reply(id: Value, reason: &str) -> String {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": INTERNAL_ERROR, "message": reason },
    })
    .to_string()
}

/// One writer owns the client's output, so replies never interleave.
fn spawn_writer(
    output: impl AsyncWrite + Unpin + Send + 'static,
) -> (
    mpsc::UnboundedSender<String>,
    tokio::task::JoinHandle<Result<(), McpStdioBridgeError>>,
) {
    let (lines, mut queued) = mpsc::unbounded_channel::<String>();
    let writer = tokio::spawn(async move {
        let mut output = output;
        while let Some(line) = queued.recv().await {
            output
                .write_all(line.as_bytes())
                .await
                .map_err(McpStdioBridgeError::Output)?;
            output
                .write_all(b"\n")
                .await
                .map_err(McpStdioBridgeError::Output)?;
            output.flush().await.map_err(McpStdioBridgeError::Output)?;
        }
        Ok(())
    });
    (lines, writer)
}

#[cfg(test)]
#[path = "mcp_stdio_bridge_test.rs"]
mod tests;
