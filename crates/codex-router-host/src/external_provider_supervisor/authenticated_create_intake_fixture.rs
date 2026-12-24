//! Scripted ACP peer, endpoint metadata, and HTTP/Unix MCP client helpers for
//! `authenticated_create_intake_test.rs`.

use std::path::Path;

use acp_client_runtime::ProviderPersistenceTarget;
use collaboration_protocol::{
    ChannelDescription, CodexGeneration, EndpointAvailability, EndpointDescription, EndpointId,
    EndpointRef, GenerationNumber, NonEmptyText, ObservationTimestamp, ProviderBindingId,
    ProviderBindingIdentity, ProviderCapabilities, ProviderCapability, ProviderCapabilityEvidence,
    ProviderCapabilityName, ProviderCapabilityStatus, ProviderKind, ProviderRuntimeIdentity,
    ProviderTransport, UuidIdentity,
};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::ExternalProviderLaunch;

const PEER_SCRIPT: &str = r#"
const fs = require('node:fs');
const readline = require('node:readline');
const capturePath = process.argv[1];
let seq = 0;
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on('line', (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.method === 'initialize') {
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0',
      id: msg.id,
      result: {
        protocolVersion: 1,
        agentCapabilities: {
          mcpCapabilities: { http: true },
          sessionCapabilities: { close: {} },
        },
      },
    }) + '\n');
  } else if (msg.method === 'session/new') {
    seq += 1;
    const sessionId = `claude-session-${seq}`;
    fs.appendFileSync(capturePath, JSON.stringify({
      sessionId,
      mcpServers: msg.params.mcpServers ?? [],
    }) + '\n');
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0',
      id: msg.id,
      result: {
        sessionId,
        modes: {
          currentModeId: 'plan',
          availableModes: [
            { id: 'plan', name: 'Plan' },
            { id: 'acceptEdits', name: 'Accept edits' },
          ],
        },
      },
    }) + '\n');
  } else if (msg.method === 'session/set_mode' || msg.method === 'session/close') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: {} }) + '\n');
  }
});
"#;

pub(super) fn peer_launch(capture_path: &Path) -> ExternalProviderLaunch {
    ExternalProviderLaunch {
        env_policy: Default::default(),
        persistence_target: ProviderPersistenceTarget::Unspecified,
        executable: std::path::PathBuf::from("node"),
        arguments: vec![
            "-e".to_owned(),
            PEER_SCRIPT.to_owned(),
            capture_path.to_string_lossy().into_owned(),
        ],
        environment: Vec::new(),
    }
}

pub(super) fn claude_binding(service_uuid: &str, epoch_uuid: &str) -> ProviderBindingIdentity {
    ProviderBindingIdentity {
        endpoint: EndpointRef {
            service_id: UuidIdentity::try_from(service_uuid.to_owned()).expect("service id"),
            endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("endpoint id"),
        },
        binding_id: ProviderBindingId::try_from("claude-binding".to_owned()).expect("binding id"),
        runtime: ProviderRuntimeIdentity {
            provider: ProviderKind::ClaudeCode.into(),
            runtime_name: NonEmptyText::try_from("claude-code".to_owned()).expect("runtime name"),
            runtime_version: None,
        },
        transport: ProviderTransport::StdioAcp,
        generation: CodexGeneration {
            service_epoch: UuidIdentity::try_from(epoch_uuid.to_owned()).expect("service epoch"),
            generation: GenerationNumber::try_from(1).expect("generation"),
        },
        capabilities: ProviderCapabilities::try_from(vec![ProviderCapability {
            name: ProviderCapabilityName::Create,
            status: ProviderCapabilityStatus::Supported,
            evidence: ProviderCapabilityEvidence::Advertised,
        }])
        .expect("capabilities"),
    }
}

pub(super) fn endpoint_description(binding: &ProviderBindingIdentity) -> EndpointDescription {
    EndpointDescription {
        endpoint: binding.endpoint.clone(),
        label: NonEmptyText::try_from("Claude Code".to_owned()).expect("label"),
        availability: EndpointAvailability::Available {
            observed_at: ObservationTimestamp::try_from("2026-12-01T00:00:00Z".to_owned())
                .expect("timestamp"),
        },
        channels: vec![ChannelDescription::ExternalProvider {
            transport: ProviderTransport::StdioAcp,
            binding_id: binding.binding_id.clone(),
            binding_generation: binding.generation.generation,
            runtime: binding.runtime.clone(),
            capabilities: binding.capabilities.clone(),
            auto_realization: None,
        }],
    }
}

pub(super) fn captured_tokens(capture_path: &Path) -> Vec<(String, String)> {
    let raw = std::fs::read_to_string(capture_path).unwrap_or_default();
    raw.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            let entry: Value = serde_json::from_str(line).expect("capture json");
            let session_id = entry["sessionId"].as_str().expect("sessionId").to_owned();
            let bearer = entry["mcpServers"][0]["headers"]
                .as_array()
                .expect("headers")
                .iter()
                .find(|header| header["name"] == "Authorization")
                .and_then(|header| header["value"].as_str())
                .and_then(|value| value.strip_prefix("Bearer "))
                .expect("Authorization Bearer token")
                .to_owned();
            (session_id, bearer)
        })
        .collect()
}

pub(super) async fn post_mcp_http(
    client: &reqwest::Client,
    url: &str,
    bearer: Option<&str>,
    tool: &str,
    arguments: Value,
) -> (reqwest::StatusCode, Value) {
    let mut request = client
        .post(url)
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": tool,
                "arguments": arguments,
            },
        }));
    if let Some(token) = bearer {
        request = request.header("authorization", format!("Bearer {token}"));
    }
    let response = request.send().await.expect("HTTP MCP request");
    let status = response.status();
    let text = response.text().await.expect("HTTP MCP body");
    let json = serde_json::from_str(&text).unwrap_or_else(|_| json!({ "raw": text }));
    (status, json)
}

pub(super) async fn post_mcp_unix(
    socket_path: &Path,
    tool: &str,
    arguments: Value,
) -> (u16, Value) {
    let body = serde_json::to_string(&json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": tool,
            "arguments": arguments,
        },
    }))
    .expect("serialize jsonrpc");
    let mut stream = tokio::net::UnixStream::connect(socket_path)
        .await
        .expect("connect owner unix socket");
    let request = format!(
        "POST /mcp/session HTTP/1.1\r\n\
         Host: localhost\r\n\
         Content-Type: application/json\r\n\
         Accept: application/json, text/event-stream\r\n\
         Content-Length: {}\r\n\
         Connection: close\r\n\r\n\
         {}",
        body.len(),
        body
    );
    stream
        .write_all(request.as_bytes())
        .await
        .expect("write unix request");
    let mut response = Vec::new();
    stream
        .read_to_end(&mut response)
        .await
        .expect("read unix response");
    let text = String::from_utf8(response).expect("utf8 http response");
    let (head, payload) = text.split_once("\r\n\r\n").expect("http header/body split");
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .expect("http status code");
    let json = serde_json::from_str(payload.trim()).unwrap_or_else(|_| json!({ "raw": payload }));
    (status, json)
}
