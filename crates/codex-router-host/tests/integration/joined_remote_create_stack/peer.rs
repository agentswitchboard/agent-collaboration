//! Scripted ACP peer, provider binding metadata, and raw HTTP MCP client helpers for
//! `joined_remote_create_stack`.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "Joined E2E peer helper fails immediately on broken fixture preconditions."
)]

use std::{net::SocketAddr, path::Path};

use acp_client_runtime::ProviderPersistenceTarget;
use codex_router_host::ExternalProviderLaunch;
use codex_router_secret_store::data_key_custody::{KeychainAccess, KeychainAccessError};
use collaboration_protocol::{
    ChannelDescription, CodexGeneration, EndpointAvailability, EndpointDescription, EndpointId,
    EndpointRef, GenerationNumber, NonEmptyText, ObservationTimestamp, ProviderBindingId,
    ProviderBindingIdentity, ProviderCapabilities, ProviderCapability, ProviderCapabilityEvidence,
    ProviderCapabilityName, ProviderCapabilityStatus, ProviderKind, ProviderRuntimeIdentity,
    ProviderTransport, UuidIdentity,
};
use serde_json::Value;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

const PEER_SCRIPT: &str = r#"
const fs = require('node:fs');
const net = require('node:net');
const readline = require('node:readline');
const capturePath = process.argv[1];
const tapPath = process.argv[2];
let seq = 0;
const endTurn = (id) => process.stdout.write(JSON.stringify({
  jsonrpc: '2.0', id, result: { stopReason: 'end_turn' },
}) + '\n');
// A prompt is reported to the test's tap and answered when the test releases it; with no
// tap listening it is answered at once.
const prompted = (msg) => {
  const text = (msg.params.prompt ?? []).map((block) => block.text ?? '').join('');
  const tap = net.connect(tapPath);
  let answered = false;
  const answer = () => { if (!answered) { answered = true; endTurn(msg.id); } };
  tap.on('error', answer);
  tap.on('connect', () => tap.write(JSON.stringify({ sessionId: msg.params.sessionId, text }) + '\n'));
  tap.on('data', answer);
  tap.on('close', answer);
};
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on('line', (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.method === 'initialize') {
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0', id: msg.id,
      result: { protocolVersion: 1, agentCapabilities: {
        loadSession: true,
        mcpCapabilities: { http: true }, sessionCapabilities: { close: {} },
      }},
    }) + '\n');
  } else if (msg.method === 'session/load') {
    // A restore: the session's MCP servers, with the headers this run was given.
    fs.appendFileSync(capturePath, JSON.stringify({
      sessionId: msg.params.sessionId, mcpServers: msg.params.mcpServers ?? [],
    }) + '\n');
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0', id: msg.id,
      result: { modes: {
        currentModeId: 'acceptEdits',
        availableModes: [
          { id: 'plan', name: 'Plan' },
          { id: 'acceptEdits', name: 'Accept edits' },
          { id: 'bypassPermissions', name: 'Bypass permissions' },
        ],
      }},
    }) + '\n');
  } else if (msg.method === 'session/new') {
    seq += 1;
    const sessionId = `remote-claude-${seq}`;
    fs.appendFileSync(capturePath, JSON.stringify({
      sessionId, mcpServers: msg.params.mcpServers ?? [],
    }) + '\n');
    process.stdout.write(JSON.stringify({
      jsonrpc: '2.0', id: msg.id,
      result: { sessionId, modes: {
        currentModeId: 'plan',
        availableModes: [
          { id: 'plan', name: 'Plan' },
          { id: 'acceptEdits', name: 'Accept edits' },
          { id: 'bypassPermissions', name: 'Bypass permissions' },
        ],
      }},
    }) + '\n');
  } else if (msg.method === 'session/prompt') {
    prompted(msg);
  } else if (msg.method === 'session/set_mode' || msg.method === 'session/close') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: {} }) + '\n');
  }
});
"#;

pub(crate) struct EnrolledFixtureKey;

impl KeychainAccess for EnrolledFixtureKey {
    fn read_secret(&self, _: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainAccessError> {
        Ok(Some(vec![0x71; 32]))
    }

    fn add_secret(&self, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainAccessError> {
        Err(KeychainAccessError::Unavailable)
    }
}

/// The Hop 1 bearer the peer was given for `session_id` when it was created.
pub(crate) fn captured_token_for(capture_path: &Path, session_id: &str) -> String {
    captured_tokens_for(capture_path, session_id)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("no captured Hop 1 bearer token for session {session_id}"))
}

/// Every Hop 1 bearer the peer was given for `session_id`, in order: at creation, then at
/// each restore.
pub(crate) fn captured_tokens_for(capture_path: &Path, session_id: &str) -> Vec<String> {
    let raw = std::fs::read_to_string(capture_path).unwrap();
    let mut tokens = Vec::new();
    for line in raw.lines() {
        let value: Value = serde_json::from_str(line).unwrap();
        if value.get("sessionId").and_then(Value::as_str) == Some(session_id)
            && let Some(servers) = value.get("mcpServers").and_then(Value::as_array)
        {
            for server in servers {
                if let Some(headers) = server.get("headers").and_then(Value::as_array) {
                    for header in headers {
                        if header.get("name").and_then(Value::as_str) == Some("Authorization")
                            && let Some(val) = header.get("value").and_then(Value::as_str)
                            && let Some(token) = val.strip_prefix("Bearer ")
                        {
                            tokens.push(token.to_owned());
                        }
                    }
                }
            }
        }
    }
    tokens
}

pub(crate) async fn post_mcp_http(
    addr: SocketAddr,
    bearer: Option<&str>,
    body: &Value,
) -> (u16, String) {
    let payload = serde_json::to_string(body).unwrap();
    let auth_header = bearer
        .map(|token| format!("Authorization: Bearer {token}\r\n"))
        .unwrap_or_default();
    let request = format!(
        "POST /mcp/session HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\n{auth_header}Content-Length: {}\r\nConnection: close\r\n\r\n{payload}",
        payload.len()
    );
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8(raw).unwrap();
    let status = text
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map_or("", |(_, b)| b)
        .to_owned();
    (status, body)
}

/// The scripted peer: `session/new` is captured to `capture_path`, and each `session/prompt`
/// is reported to the Unix socket at `prompt_tap` (when a case listens there) and answered
/// `end_turn` once the case releases it.
pub(crate) fn peer_launch(capture_path: &Path, prompt_tap: &Path) -> ExternalProviderLaunch {
    ExternalProviderLaunch {
        env_policy: Default::default(),
        persistence_target: ProviderPersistenceTarget::Unspecified,
        executable: std::path::PathBuf::from("node"),
        arguments: vec![
            "-e".to_owned(),
            PEER_SCRIPT.to_owned(),
            capture_path.to_string_lossy().into_owned(),
            prompt_tap.to_string_lossy().into_owned(),
        ],
        environment: Vec::new(),
    }
}

pub(crate) fn claude_binding(service_uuid: &str, epoch_uuid: &str) -> ProviderBindingIdentity {
    provider_binding(service_uuid, epoch_uuid, ProviderKind::ClaudeCode)
}

pub(crate) fn provider_binding(
    service_uuid: &str,
    epoch_uuid: &str,
    provider: ProviderKind,
) -> ProviderBindingIdentity {
    let endpoint_id = provider.canonical_endpoint_id();
    let runtime_name = match provider {
        ProviderKind::Codex => panic!("the native child is not an external peer"),
        ProviderKind::ClaudeCode => "claude-code",
        ProviderKind::Cursor => "cursor",
        ProviderKind::Antigravity => "antigravity",
    };
    ProviderBindingIdentity {
        endpoint: EndpointRef {
            service_id: UuidIdentity::try_from(service_uuid.to_owned()).unwrap(),
            endpoint_id: EndpointId::try_from(endpoint_id.to_owned()).unwrap(),
        },
        binding_id: ProviderBindingId::try_from(format!("{runtime_name}-binding")).unwrap(),
        runtime: ProviderRuntimeIdentity {
            provider,
            runtime_name: NonEmptyText::try_from(runtime_name.to_owned()).unwrap(),
            runtime_version: None,
        },
        transport: ProviderTransport::StdioAcp,
        generation: CodexGeneration {
            service_epoch: UuidIdentity::try_from(epoch_uuid.to_owned()).unwrap(),
            generation: GenerationNumber::try_from(1).unwrap(),
        },
        capabilities: ProviderCapabilities::try_from(
            [ProviderCapabilityName::Create, ProviderCapabilityName::Load]
                .into_iter()
                .map(|name| ProviderCapability {
                    name,
                    status: ProviderCapabilityStatus::Supported,
                    evidence: ProviderCapabilityEvidence::Advertised,
                })
                .collect::<Vec<_>>(),
        )
        .unwrap(),
    }
}

pub(super) fn endpoint_description(binding: &ProviderBindingIdentity) -> EndpointDescription {
    EndpointDescription {
        endpoint: binding.endpoint.clone(),
        label: NonEmptyText::try_from("Claude Code".to_owned()).unwrap(),
        availability: EndpointAvailability::Available {
            observed_at: ObservationTimestamp::try_from("2026-12-01T00:00:00Z".to_owned()).unwrap(),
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

/// Writes a live writable Claude terminal record (`<pid>.json`) into `dir`.
pub(in super::super) fn seed_writable_claude_peer(dir: &Path, session_id: &str) {
    std::fs::create_dir_all(dir).unwrap();
    let pid = std::process::id();
    let record = serde_json::json!({
        "pid": pid,
        "sessionId": session_id,
        "startedAt": 4_102_444_800_000_i64,
        "peerProtocol": 1,
        "messagingSocketPath": dir.join("peer.sock"),
    });
    std::fs::write(dir.join(format!("{pid}.json")), record.to_string()).unwrap();
}

/// Writes an unreadable live Claude terminal record (`<pid>.json`) into `dir` so
/// `ClaudeCodeSessionRegistry::lookup` returns `Err(PeerRegistryError::LiveUnreadable)`.
pub(in super::super) fn seed_unreadable_claude_peer(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    let pid = std::process::id();
    std::fs::write(dir.join(format!("{pid}.json")), "{unreadable").unwrap();
}

/// Removes all peer records from `dir` so `ClaudeCodeSessionRegistry::lookup` sees `Absent`.
pub(in super::super) fn clear_claude_peers(dir: &Path) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}
