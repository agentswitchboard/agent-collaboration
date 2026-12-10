//! A direct `/mcp/session` caller: one JSON-RPC `tools/call` per read, with the normal MCP
//! headers and the caller's credential, as a daemon or the TUI sends it.

use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE};
use serde_json::{Value, json};

/// The MCP protocol version the Host's endpoints serve (collaboration-mcp's
/// `TEST_PROTOCOL_VERSION`).
const PROTOCOL_VERSION: &str = "2025-11-25";

/// One read tool call's answer: HTTP status, content type and body.
pub(super) struct ReadAnswer {
    pub(super) status: u16,
    pub(super) content_type: String,
    pub(super) body: String,
}

impl ReadAnswer {
    /// The tool result's structured content (a read reply or ending).
    pub(super) fn structured(&self) -> Value {
        serde_json::from_str::<Value>(&self.body).map_or(Value::Null, |message| {
            message["result"]["structuredContent"].clone()
        })
    }
}

pub(super) struct DirectReader {
    http: reqwest::Client,
    url: String,
    /// The `Host` a request names when it arrives through Tailscale Serve, not loopback.
    host: Option<String>,
}

impl DirectReader {
    /// A loopback caller of the session endpoint at `url`.
    pub(super) fn loopback(url: String) -> Self {
        Self {
            http: reqwest::Client::builder()
                .no_proxy()
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            url,
            host: None,
        }
    }

    /// The same endpoint reached through Tailscale Serve, which forwards `authority` as `Host`.
    pub(super) fn through_proxy(url: String, authority: &str) -> Self {
        Self {
            host: Some(authority.to_owned()),
            ..Self::loopback(url)
        }
    }

    /// Opens a follow and reads its server-sent events until `events` have arrived or the
    /// stream ends; answers each event's JSON-RPC message, in order. The stream stays open
    /// for live events afterwards, so the caller drops it here.
    pub(super) async fn follow_events(
        &self,
        arguments: &Value,
        credential: &str,
        events: usize,
    ) -> reqwest::Result<Vec<Value>> {
        let mut response = self
            .send("session_read_follow", arguments, Some(credential))
            .await?;
        let mut text = String::new();
        let mut messages = Vec::new();
        while messages.len() < events {
            let Some(chunk) = response.chunk().await? else {
                break;
            };
            text.push_str(&String::from_utf8_lossy(&chunk));
            while let Some(end) = text.find("\n\n") {
                let event: String = text.drain(..end + 2).collect();
                if let Some(data) = event
                    .lines()
                    .find_map(|line| line.strip_prefix("data:"))
                    .map(str::trim)
                    .filter(|data| !data.is_empty())
                {
                    messages.push(serde_json::from_str(data).unwrap_or(Value::Null));
                }
            }
        }
        Ok(messages)
    }

    /// Calls read tool `tool` with `arguments`, presenting `credential` as the
    /// `Authorization` header when there is one.
    pub(super) async fn call(
        &self,
        tool: &str,
        arguments: &Value,
        credential: Option<&str>,
    ) -> reqwest::Result<ReadAnswer> {
        let response = self.send(tool, arguments, credential).await?;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        Ok(ReadAnswer {
            status,
            content_type,
            body: response.text().await?,
        })
    }

    async fn send(
        &self,
        tool: &str,
        arguments: &Value,
        credential: Option<&str>,
    ) -> reqwest::Result<reqwest::Response> {
        let body = json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": { "name": tool, "arguments": arguments },
        });
        let mut request = self
            .http
            .post(&self.url)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .header("mcp-protocol-version", PROTOCOL_VERSION)
            .body(body.to_string());
        if let Some(host) = &self.host {
            request = request.header(reqwest::header::HOST, host);
        }
        if let Some(credential) = credential {
            request = request.header(AUTHORIZATION, credential);
        }
        request.send().await
    }
}

/// The `Authorization` value that presents a Switchboard ticket.
pub(super) fn ticket_credential(token: &str) -> String {
    format!("SwitchboardTicket {token}")
}
