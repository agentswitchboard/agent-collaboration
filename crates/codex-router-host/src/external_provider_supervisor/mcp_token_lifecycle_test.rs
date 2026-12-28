//! Host-level lifecycle proof for per-session Hop 1 MCP bearer tokens on HTTP and stdio MCP.

use std::{os::unix::fs::PermissionsExt as _, path::Path, sync::Arc};

use acp_client_runtime::{McpHttpServer, ProviderModelPicker, ProviderPersistenceTarget};
use collaboration_contracts::{
    McpTokenAuthOutcome, ProviderConversationBackend, SessionMcpTokenAuthenticator,
    SessionTokenAtCreation, SessionTokenIssuance,
};
use collaboration_protocol::{
    CodexGeneration, ConversationCloseRequest, ConversationCreateRequest,
    ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, EndpointId, EndpointRef, GenerationNumber, NonEmptyText,
    OperationId, ProviderBindingId, ProviderBindingIdentity, ProviderCapabilities,
    ProviderCapability, ProviderCapabilityEvidence, ProviderCapabilityName,
    ProviderCapabilityStatus, ProviderIdentity, ProviderKind, ProviderRequestedPolicy,
    ProviderRequestedSettings, ProviderRuntimeIdentity, ProviderTransport,
    ProviderWorkingDirectory, RouterAccess, SessionRef, UuidIdentity,
};
use collaboration_service::SessionMcpTokenRegistry;
use switchboard_session_store::ProviderOperationStore;
use tokio::sync::Mutex;

use super::ExternalProviderSupervisor;
use crate::{ExternalProviderLaunch, ExternalProviderRuntime};

const PEER_SCRIPT: &str = r#"
const fs = require('node:fs');
const readline = require('node:readline');
const capturePath = process.argv[1];
const httpMcp = process.argv[2] === 'http';
const behavior = process.argv[3] || 'normal';
let seq = 0;
function readStdioToken(servers) {
  const args = (servers[0] && servers[0].args) || [];
  const idx = args.indexOf('--bearer-token-file');
  if (idx >= 0 && args[idx + 1] && fs.existsSync(args[idx + 1])) {
    return { tokenFile: args[idx + 1], token: fs.readFileSync(args[idx + 1], 'utf8').trim() };
  }
  return {};
}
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
          loadSession: behavior === 'fail-load' || behavior === 'fail-restore-activation' || behavior === 'restore-after-close',
          mcpCapabilities: { http: httpMcp },
          sessionCapabilities: { close: {} },
        },
      },
    }) + '\n');
  } else if (msg.method === 'session/new') {
    seq += 1;
    const mcpServers = msg.params.mcpServers ?? [];
    fs.appendFileSync(capturePath, JSON.stringify({
      method: 'session/new',
      mcpServers,
      ...readStdioToken(mcpServers),
    }) + '\n');
    const result = behavior === 'fail-create'
      ? {
          sessionId: `peer-session-${seq}`,
          modes: { currentModeId: 'plan', availableModes: [{ id: 'plan', name: 'Plan' }] },
        }
      : (behavior === 'fail-restore-activation' || behavior === 'partial-settings-then-crash')
        ? {
            sessionId: `peer-session-${seq}`,
            modes: {
              currentModeId: 'plan',
              availableModes: [
                { id: 'plan', name: 'Plan' },
                { id: 'acceptEdits', name: 'Accept edits' },
              ],
            },
          }
        : { sessionId: `peer-session-${seq}` };
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result }) + '\n');
  } else if (msg.method === 'session/set_mode') {
    if (behavior === 'partial-settings-then-crash') {
      process.stdout.write(JSON.stringify({
        jsonrpc: '2.0',
        id: msg.id,
        error: { code: -32000, message: 'simulated mode apply failure' },
      }) + '\n');
    } else {
      process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: {} }) + '\n');
    }
  } else if (msg.method === 'session/load') {
    const mcpServers = msg.params.mcpServers ?? [];
    fs.appendFileSync(capturePath, JSON.stringify({
      method: 'session/load',
      mcpServers,
      ...readStdioToken(mcpServers),
    }) + '\n');
    if (behavior === 'fail-restore-activation') {
      process.stdout.write(JSON.stringify({
        jsonrpc: '2.0',
        id: msg.id,
        result: {
          modes: { currentModeId: 'plan', availableModes: [{ id: 'plan', name: 'Plan' }] },
        },
      }) + '\n');
    } else if (behavior === 'restore-after-close') {
      process.stdout.write(JSON.stringify({
        jsonrpc: '2.0',
        id: msg.id,
        result: {},
      }) + '\n');
    } else {
      process.stdout.write(JSON.stringify({
        jsonrpc: '2.0',
        id: msg.id,
        error: { code: -32000, message: 'simulated restore failure' },
      }) + '\n');
    }
  } else if (msg.method === 'session/prompt') {
    if (behavior === 'crash-on-prompt' || behavior === 'partial-settings-then-crash') {
      process.exit(1);
    }
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: { stopReason: 'end_turn' } }) + '\n');
  } else if (msg.method === 'session/close') {
    process.stdout.write(JSON.stringify({ jsonrpc: '2.0', id: msg.id, result: {} }) + '\n');
  }
});
"#;

fn peer_launch(capture_path: &Path, supports_http_mcp: bool) -> ExternalProviderLaunch {
    peer_launch_with_behavior(capture_path, supports_http_mcp, "normal")
}

fn peer_launch_with_behavior(
    capture_path: &Path,
    supports_http_mcp: bool,
    behavior: &str,
) -> ExternalProviderLaunch {
    ExternalProviderLaunch {
        env_policy: Default::default(),
        persistence_target: ProviderPersistenceTarget::Unspecified,
        executable: std::path::PathBuf::from("node"),
        arguments: vec![
            "-e".to_owned(),
            PEER_SCRIPT.to_owned(),
            capture_path.to_string_lossy().into_owned(),
            if supports_http_mcp { "http" } else { "stdio" }.to_owned(),
            behavior.to_owned(),
        ],
        environment: Vec::new(),
    }
}

fn binding_identity(service_uuid: &str, epoch_uuid: &str) -> ProviderBindingIdentity {
    ProviderBindingIdentity {
        endpoint: EndpointRef {
            service_id: UuidIdentity::try_from(service_uuid.to_owned()).expect("service id"),
            endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("endpoint id"),
        },
        binding_id: ProviderBindingId::try_from("claude-binding".to_owned()).expect("binding id"),
        runtime: ProviderRuntimeIdentity {
            provider: ProviderKind::ClaudeCode,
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

fn caller_identity() -> ProviderIdentity {
    serde_json::from_value(serde_json::json!({ "humanId": "hop1-lifecycle-operator" }))
        .expect("caller")
}

fn create_request(
    endpoint: EndpointRef,
    operation_uuid: &str,
    cwd: &Path,
) -> ConversationCreateRequest {
    let caller = caller_identity();
    ConversationCreateRequest {
        session_kind: None,
        operation_id: OperationId::try_from(operation_uuid.to_owned()).expect("operation id"),
        endpoint,
        generation: None,
        working_directory: ProviderWorkingDirectory::try_from(cwd.display().to_string())
            .expect("cwd"),
        created_by: caller.clone(),
        approver: caller,
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        settings: Some(ProviderRequestedSettings {
            mode: Some("auto".to_owned()),
            ..Default::default()
        }),
        work_roots: Vec::new(),
        target_machine_id: None,
        full_access_approval_id: None,
    }
}

async fn wait_created_session(
    supervisor: &ExternalProviderSupervisor,
    operation_id: OperationId,
) -> SessionRef {
    let wait = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: 10.try_into().expect("timeout"),
        })
        .await
        .expect("wait create");
    match wait.output {
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Created { target, .. },
        } => target,
        other => panic!("expected Created settlement, got {other:?}"),
    }
}

#[tokio::test]
async fn http_mcp_sessions_receive_unique_bound_bearer_headers_and_revoke_on_close() {
    let root = tempfile::tempdir().expect("tempdir");
    let capture_path = root.path().join("captured-http.jsonl");
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.path().join("ops.sqlite"))
            .await
            .expect("store"),
    ));
    let hub = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
        clock.clone(),
        crate::provider_test_support::registration_scope(store.clone()),
    ));
    let identity = binding_identity(
        "019c0000-0000-7000-8000-000000000101",
        "019c0000-0000-7000-8000-000000000102",
    );
    let hub_endpoint = serde_json::to_value(&identity.endpoint)
        .and_then(serde_json::from_value)
        .expect("hub endpoint");
    let runtime = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
        peer_launch(&capture_path, true),
        ProviderModelPicker::Standard,
        vec![
            McpHttpServer::new("router-session", "http://127.0.0.1:41971/mcp/session")
                .with_stdio_bridge(acp_client_runtime::McpStdioBridge {
                    executable: "/usr/local/bin/codex-router".into(),
                    arguments: vec!["mcp-stdio-bridge".to_owned()],
                }),
        ],
        hub.clone(),
        hub_endpoint,
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock.clone(),
    )
    .await
    .expect("initialize http runtime");
    let mcp_tokens = Arc::new(SessionMcpTokenRegistry::new());
    let supervisor = ExternalProviderSupervisor::new_with_mcp_tokens(
        vec![runtime.into_binding(identity.clone())],
        store,
        Some(hub),
        None,
        clock,
        mcp_tokens.clone(),
    )
    .expect("supervisor");
    supervisor.enable_unregistered_create_for_test();

    let op1 = OperationId::try_from("019c0000-0000-7000-8000-000000000111".to_owned()).expect("op");
    supervisor
        .create(create_request(
            identity.endpoint.clone(),
            op1.as_str(),
            root.path(),
        ))
        .await
        .expect("create 1");
    let session1 = wait_created_session(&supervisor, op1).await;

    let op2 = OperationId::try_from("019c0000-0000-7000-8000-000000000112".to_owned()).expect("op");
    supervisor
        .create(create_request(
            identity.endpoint.clone(),
            op2.as_str(),
            root.path(),
        ))
        .await
        .expect("create 2");
    let session2 = wait_created_session(&supervisor, op2).await;

    assert_eq!(
        mcp_tokens.request(&session1).await,
        SessionTokenIssuance::Issued,
        "shipping Host token issuer must report Issued for bound sessions"
    );

    let captured = std::fs::read_to_string(&capture_path).expect("read captured jsonl");
    let entries: Vec<serde_json::Value> = captured
        .lines()
        .map(|line| serde_json::from_str(line).expect("json line"))
        .collect();
    assert_eq!(entries.len(), 2);

    let extract_bearer = |entry: &serde_json::Value| -> String {
        let server = &entry["mcpServers"][0];
        assert_eq!(server["type"], "http");
        let url = server["url"].as_str().expect("url");
        assert!(
            !url.contains("sb_mcp_"),
            "bearer token must never appear in MCP URL"
        );
        let auth = server["headers"]
            .as_array()
            .expect("headers")
            .iter()
            .find(|header| header["name"] == "Authorization")
            .and_then(|header| header["value"].as_str())
            .expect("Authorization header");
        auth.strip_prefix("Bearer ")
            .expect("Bearer prefix")
            .to_owned()
    };

    let token1 = extract_bearer(&entries[0]);
    let token2 = extract_bearer(&entries[1]);
    assert_ne!(token1, token2, "each session must get a distinct token");
    assert_eq!(
        mcp_tokens.authenticate(&token1),
        McpTokenAuthOutcome::Authenticated(session1.clone())
    );
    assert_eq!(
        mcp_tokens.authenticate(&token2),
        McpTokenAuthOutcome::Authenticated(session2.clone())
    );

    let close_op =
        OperationId::try_from("019c0000-0000-7000-8000-000000000113".to_owned()).expect("close op");
    let caller = caller_identity();
    supervisor
        .close(ConversationCloseRequest {
            operation_id: close_op.clone(),
            target: session1.clone(),
            generation: None,
            requested_by: caller.clone(),
            approver: caller,
        })
        .await
        .expect("close session 1");
    let _ = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: close_op,
            timeout_seconds: 10.try_into().expect("timeout"),
        })
        .await
        .expect("wait close");

    assert_eq!(
        mcp_tokens.authenticate(&token1),
        McpTokenAuthOutcome::Rejected,
        "closing a session must revoke its Hop 1 MCP bearer token"
    );
    assert_eq!(
        mcp_tokens.authenticate(&token2),
        McpTokenAuthOutcome::Authenticated(session2),
        "closing session 1 must not revoke session 2"
    );

    supervisor.shutdown().await.expect("shutdown");
    assert_eq!(
        mcp_tokens.authenticate(&token2),
        McpTokenAuthOutcome::Rejected,
        "supervisor shutdown must revoke remaining Hop 1 MCP tokens"
    );
}

#[tokio::test]
async fn stdio_mcp_sessions_receive_0600_token_file_and_unlink_on_shutdown() {
    let root = tempfile::tempdir().expect("tempdir");
    let capture_path = root.path().join("captured-stdio.jsonl");
    let token_dir = root.path().join("mcp-tokens");
    let clock = crate::external_provider_runtime::acp_scripted_fixture::manual_clock();
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.path().join("ops.sqlite"))
            .await
            .expect("store"),
    ));
    let hub = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
        clock.clone(),
        crate::provider_test_support::registration_scope(store.clone()),
    ));
    let identity = binding_identity(
        "019c0000-0000-7000-8000-000000000201",
        "019c0000-0000-7000-8000-000000000202",
    );
    let hub_endpoint = serde_json::to_value(&identity.endpoint)
        .and_then(serde_json::from_value)
        .expect("hub endpoint");
    let runtime = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
        peer_launch(&capture_path, false),
        ProviderModelPicker::Standard,
        vec![
            McpHttpServer::new("router-session", "http://127.0.0.1:41971/mcp/session")
                .with_stdio_bridge(acp_client_runtime::McpStdioBridge {
                    executable: "/usr/local/bin/codex-router".into(),
                    arguments: vec!["mcp-stdio-bridge".to_owned()],
                }),
        ],
        hub.clone(),
        hub_endpoint,
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock.clone(),
    )
    .await
    .expect("initialize stdio runtime");
    let mcp_tokens = Arc::new(
        SessionMcpTokenRegistry::with_stdio_token_dir(token_dir.clone())
            .expect("stdio token registry"),
    );
    let supervisor = ExternalProviderSupervisor::new_with_mcp_tokens(
        vec![runtime.into_binding(identity.clone())],
        store,
        Some(hub),
        None,
        clock,
        mcp_tokens.clone(),
    )
    .expect("supervisor");
    supervisor.enable_unregistered_create_for_test();

    let op = OperationId::try_from("019c0000-0000-7000-8000-000000000211".to_owned()).expect("op");
    supervisor
        .create(create_request(
            identity.endpoint.clone(),
            op.as_str(),
            root.path(),
        ))
        .await
        .expect("create stdio session");
    let session = wait_created_session(&supervisor, op).await;

    let captured = std::fs::read_to_string(&capture_path).expect("read captured jsonl");
    let entry: serde_json::Value =
        serde_json::from_str(captured.lines().next().expect("entry")).expect("json");
    let server = &entry["mcpServers"][0];
    let args: Vec<&str> = server["args"]
        .as_array()
        .expect("stdio args")
        .iter()
        .map(|arg| arg.as_str().expect("arg str"))
        .collect();
    assert!(
        args.iter().all(|arg| !arg.contains("sb_mcp_")),
        "bearer token secret must never appear in stdio argv"
    );
    assert!(
        server["env"].as_array().is_some_and(Vec::is_empty),
        "bearer token secret must never appear in stdio env"
    );
    let flag_pos = args
        .iter()
        .position(|arg| *arg == "--bearer-token-file")
        .expect("--bearer-token-file flag");
    let token_file_path = std::path::PathBuf::from(args[flag_pos + 1]);
    assert!(token_file_path.starts_with(&token_dir));
    let dir_mode = std::fs::metadata(&token_dir)
        .expect("dir metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dir_mode, 0o700);
    let file_mode = std::fs::metadata(&token_file_path)
        .expect("file metadata")
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(file_mode, 0o600);

    let file_token = std::fs::read_to_string(&token_file_path)
        .expect("read token file")
        .trim()
        .to_owned();
    assert!(file_token.starts_with("sb_mcp_"));
    assert_eq!(
        mcp_tokens.authenticate(&file_token),
        McpTokenAuthOutcome::Authenticated(session)
    );

    supervisor.shutdown().await.expect("shutdown");
    assert_eq!(
        mcp_tokens.authenticate(&file_token),
        McpTokenAuthOutcome::Rejected
    );
    assert!(
        !token_file_path.exists(),
        "0600 stdio token file must be unlinked on shutdown"
    );
}

#[path = "mcp_token_lifecycle_failure_test.rs"]
mod failure_revocation_tests;

#[path = "mcp_token_partial_settings_test.rs"]
mod partial_settings_tests;
