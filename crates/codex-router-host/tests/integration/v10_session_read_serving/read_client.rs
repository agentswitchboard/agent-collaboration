//! A direct `/mcp/session` caller: one JSON-RPC `tools/call` per read, with the normal MCP
//! headers and the caller's credential, as a daemon or the TUI sends it.

use std::path::Path;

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
    pub(super) fn unix_socket(socket_path: &Path) -> Self {
        Self {
            http: reqwest::Client::builder()
                .unix_socket(socket_path)
                .no_proxy()
                .build()
                .expect("build the control socket client"),
            url: "http://localhost/mcp/session".to_owned(),
            host: None,
        }
    }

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

    /// A caller of the session endpoint at `url` from another machine, such as a tailnet peer
    /// reaching it through Tailscale Serve over HTTPS.
    pub(super) fn remote(url: String) -> Self {
        Self::loopback(url)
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
        let mut follow = self.open_follow(arguments, credential).await?;
        let mut messages = Vec::new();
        while messages.len() < events {
            let Some(message) = follow.next_message().await? else {
                break;
            };
            messages.push(message);
        }
        Ok(messages)
    }

    /// Opens a follow whose server-sent events the caller reads one at a time, so it can act
    /// on the session between them.
    pub(super) async fn open_follow(
        &self,
        arguments: &Value,
        credential: &str,
    ) -> reqwest::Result<FollowStream> {
        Ok(FollowStream {
            response: self
                .send("session_read_follow", arguments, Some(credential))
                .await?,
            text: String::new(),
        })
    }

    /// Calls read tool `tool` with the owner's ticket and their local owner proof, as a load
    /// requires.
    pub(super) async fn call_as_owner(
        &self,
        tool: &str,
        arguments: &Value,
        ticket: &str,
        proof: &str,
    ) -> reqwest::Result<ReadAnswer> {
        Self::answer(
            self.send_with(tool, arguments, Some(ticket), Some(proof))
                .await?,
        )
        .await
    }

    /// Calls read tool `tool` with `arguments`, presenting `credential` as the
    /// `Authorization` header when there is one.
    pub(super) async fn call(
        &self,
        tool: &str,
        arguments: &Value,
        credential: Option<&str>,
    ) -> reqwest::Result<ReadAnswer> {
        Self::answer(self.send(tool, arguments, credential).await?).await
    }

    async fn answer(response: reqwest::Response) -> reqwest::Result<ReadAnswer> {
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
        self.send_with(tool, arguments, credential, None).await
    }

    /// One request, with the local owner proof header when `proof` is given.
    async fn send_with(
        &self,
        tool: &str,
        arguments: &Value,
        credential: Option<&str>,
        proof: Option<&str>,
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
        if let Some(proof) = proof {
            request = request.header(collaboration_mcp::LOCAL_OWNER_PROOF_HEADER, proof);
        }
        request.send().await
    }
}

/// One open follow's server-sent events.
pub(super) struct FollowStream {
    response: reqwest::Response,
    text: String,
}

impl FollowStream {
    /// The next event's JSON-RPC message, or `None` when the stream ended.
    pub(super) async fn next_message(&mut self) -> reqwest::Result<Option<Value>> {
        loop {
            while let Some(end) = self.text.find("\n\n") {
                let event: String = self.text.drain(..end + 2).collect();
                if let Some(data) = event
                    .lines()
                    .find_map(|line| line.strip_prefix("data:"))
                    .map(str::trim)
                    .filter(|data| !data.is_empty())
                {
                    return Ok(Some(serde_json::from_str(data).unwrap_or(Value::Null)));
                }
            }
            let Some(chunk) = self.response.chunk().await? else {
                return Ok(None);
            };
            self.text.push_str(&String::from_utf8_lossy(&chunk));
        }
    }
}

/// The `Authorization` value that presents a Switchboard ticket.
pub(super) fn ticket_credential(token: &str) -> String {
    format!("SwitchboardTicket {token}")
}
