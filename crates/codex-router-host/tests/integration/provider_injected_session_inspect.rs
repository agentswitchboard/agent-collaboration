//! DEL-14 V14.4 (vii). The ACP process makes every HTTP request using its injected servers.
#![expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    reason = "Missing fixture inputs or unexpected protocol frames must fail the journey."
)]

use std::{fs, os::unix::fs::PermissionsExt as _, path::Path, sync::Arc};

use codex_native_integration::NativeSchemaExport;
use codex_router_host::{
    BackendSchemaEvidence, CollaborationRuntime, CollaborationRuntimeInputs,
    ExternalProviderLaunchBinding, ExternalProviderStartup,
};
use collaboration_client::{CollaborationClient, ConversationOperationResult};
use collaboration_protocol::{
    ChannelDescription, CodexGeneration, ConversationCreateRequest, ConversationLoadRequest,
    ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, ConversationPromptRequest, EndpointAvailability, EndpointRef,
    MessageContent, MessageDelivery, NativeInspectResult, OperationEffect, OperationId,
    ProviderRequestedPolicy, ProviderRequestedSettings, RouterAccess, SessionRef,
};
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use tokio::net::UnixListener;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

use crate::provider_conversation_submission::{
    submit_provider_create, submit_provider_load, submit_provider_prompt,
};

const THREAD: &str = "seeded-live-codex-thread";
const PEER: &str = r#"#!/usr/bin/env node
import { createInterface } from 'node:readline';
import { readFileSync, writeFileSync } from 'node:fs';
import { DatabaseSync } from 'node:sqlite';
import { isDeepStrictEqual } from 'node:util';
import assert from 'node:assert/strict';

const local = name => new URL(name, import.meta.url);
let servers;
function injected(entries) {
  assert.equal(entries.length, 3);
  const routes = {};
  for (const group of ['session', 'coordination', 'workspace']) {
    const entry = entries.find(s => s.name === 'router-' + group);
    assert.equal(entry.type, 'http');
    const url = new URL(entry.url);
    assert.equal(url.protocol, 'http:');
    assert.equal(url.hostname, '127.0.0.1');
    assert.equal(url.pathname, '/mcp/' + group);
    if (routes.session) assert.equal(url.origin, routes.session.url.origin);
    const auth = entry.headers.filter(h => h.name === 'Authorization');
    assert.equal(auth.length, 1);
    assert.ok(/^Bearer \S+$/.test(auth[0].value));
    routes[group] = { url, authorization: auth[0].value };
  }
  return routes;
}

async function call(route, target) {
  const legacy = !target;
  const request = legacy ? {method:'tools/list',params:{}} :
    {method:'tools/call',params:{name:'session_inspect', arguments:{target}}};
  const response = await fetch(legacy ? new URL('/mcp', route.url) : route.url, {
    method:'POST', redirect:'error',
    headers:{'Content-Type':'application/json', Accept:'application/json, text/event-stream',
      'MCP-Protocol-Version':'2025-11-25', Authorization:route.authorization},
    body:JSON.stringify({jsonrpc:'2.0',id:1,...request})
  });
  const text = await response.text();
  const data = text.split('\n').find(line => line.startsWith('data: {'));
  return {status:response.status, body:response.ok ? JSON.parse(data?.slice(6) ?? text) : null};
}

async function probe() {
  const target = JSON.parse(readFileSync(local('target.json'), 'utf8'));
  // Bracket only the HTTP calls. Admission and settlement of the enclosing prompt both write.
  const db = new DatabaseSync(local('provider-operations.sqlite'), {readOnly:true});
  const snapshot = () => ({
    sessions:db.prepare('SELECT * FROM provider_session_records ORDER BY rowid').all(),
    operations:db.prepare('SELECT * FROM provider_operations ORDER BY rowid').all(),
    version:db.prepare('PRAGMA data_version').get().data_version
  });
  const before = snapshot();
  assert.ok(before.sessions.some(row => row.target_session_id === 'inspect-probe'));
  const success = await call(servers.session, target);
  const unchanged = isDeepStrictEqual(before, snapshot());
  const unknown = structuredClone(target);
  unknown.endpoint.endpointId = 'missing-native';
  const refusal = await call(servers.session, unknown);
  const coordination = await call(servers.coordination, target);
  const workspace = await call(servers.workspace, target);
  const legacy = await call(servers.session);
  const controlsUnchanged = isDeepStrictEqual(before, snapshot());
  db.close();
  writeFileSync(local('observed.json'), JSON.stringify({
    success, refusal, coordination, workspace, legacy, unchanged, controlsUnchanged
  }), {mode:0o600});
}

for await (const line of createInterface({input:process.stdin})) {
  const {method, params, id} = JSON.parse(line);
  if (id === undefined) continue;
  let result = {};
  if (method === 'initialize') {
    result = {protocolVersion:1, authMethods:[{id:'cursor_login',name:'Cursor login'}], agentCapabilities:{loadSession:true,mcpCapabilities:{http:true}}};
  } else if (method === 'authenticate') {
    assert.equal(params.methodId,'cursor_login');
  } else if (method === 'cursor/list_available_models') {
    result = {models:[]};
  } else if (method === 'session/new') {
    servers = injected(params.mcpServers);
    result = {sessionId:'inspect-probe'};
  } else if (method === 'session/load') {
    assert.equal(params.sessionId, 'inspect-probe');
    servers = injected(params.mcpServers);
  } else if (method === 'session/prompt') {
    assert.equal(params.sessionId, 'inspect-probe');
    await probe();
    result = {stopReason:'end_turn'};
  } else {
    assert.ok(['session/set_mode','session/close'].includes(method));
  }
  process.stdout.write(JSON.stringify({jsonrpc:'2.0',id,result}) + '\n');
}
"#;

async fn native_schema(root: &Path) -> Arc<NativeSchemaExport> {
    let generator = root.join("schema-generator");
    let mut definitions = serde_json::Map::new();
    for operation in [
        "ThreadRead",
        "ThreadResume",
        "ThreadStart",
        "ThreadLoadedList",
        "TurnStart",
        "TurnSteer",
        "TurnInterrupt",
    ] {
        for suffix in ["Params", "Response"] {
            definitions.insert(format!("{operation}{suffix}"), json!({"type":"object"}));
        }
    }
    let schema = json!({"definitions":{"v2":definitions}});
    fs::write(&generator, format!("#!/bin/sh\ncat > \"$5/codex_app_server_protocol.schemas.json\" <<'SCHEMA'\n{schema}\nSCHEMA\n")).expect("schema generator");
    fs::set_permissions(&generator, fs::Permissions::from_mode(0o700))
        .expect("executable generator");
    let identity = codex_native_integration::executable_identity(&generator)
        .await
        .expect("schema identity");
    Arc::new(
        NativeSchemaExport::generate(&identity, &root.join("schema"))
            .await
            .expect("fixture export"),
    )
}

async fn native_calls(listener: UnixListener, shutdown: CancellationToken) -> Vec<String> {
    let mut methods = Vec::new();
    loop {
        let (stream, _) = tokio::select! {
            biased;
            accepted = listener.accept() => accepted.expect("native connection"),
            () = shutdown.cancelled() => return methods,
        };
        let mut socket = tokio_tungstenite::accept_async(stream)
            .await
            .expect("native upgrade");
        while let Some(Ok(Message::Text(frame))) = socket.next().await {
            let request: Value = serde_json::from_str(&frame).expect("native request");
            let method = request["method"].as_str().expect("native method");
            methods.push(method.to_owned());
            let result = match method {
                "initialize" => json!({}),
                "initialized" => {
                    assert!(request.get("id").is_none());
                    continue;
                }
                "thread/read" => {
                    assert_eq!(
                        request["params"],
                        json!({"threadId":THREAD,"includeTurns":false})
                    );
                    json!({"thread":{"id":THREAD,"cwd":"/work","status":{"type":"idle"},"turns":[]}})
                }
                other => panic!("unexpected backend method {other}"),
            };
            socket
                .send(Message::Text(
                    json!({"id":request["id"],"result":result})
                        .to_string()
                        .into(),
                ))
                .await
                .expect("native reply");
        }
    }
}

fn assert_observations(root: &Path, target: &SessionRef, generation: &CodexGeneration) {
    let report: Value =
        serde_json::from_slice(&fs::read(root.join("observed.json")).expect("ACP observations"))
            .expect("report JSON");
    for name in ["success", "refusal", "coordination", "workspace"] {
        assert_eq!(report[name]["status"], 200, "{name}");
        assert_eq!(report[name]["body"]["id"], 1);
    }
    // McpToolOutput is private and untagged. Decode its public success branch directly.
    let success = &report["success"]["body"]["result"];
    assert_eq!(success["isError"], false, "{success}");
    let inspect: NativeInspectResult =
        serde_json::from_value(success["structuredContent"].clone()).expect("typed inspection");
    assert_eq!(&inspect.target, target);
    assert_eq!(&inspect.generation, generation);
    assert_eq!(inspect.thread["id"], THREAD);
    assert_eq!(inspect.thread["status"]["type"], "idle");
    assert_eq!(report["unchanged"], true);
    let refusal = &report["refusal"]["body"]["result"];
    assert_eq!(refusal["isError"], true);
    let error = &refusal["structuredContent"];
    assert_eq!(error["mcpResult"], "error");
    assert_eq!(error["kind"], "rejected");
    assert_eq!(error["serviceKind"], "endpointNotFound", "{error}");
    assert_eq!(error["effect"], json!(OperationEffect::None));
    for name in ["coordination", "workspace"] {
        let body = &report[name]["body"];
        assert_eq!(body["error"]["code"], -32602, "{name}: {body}");
        assert_eq!(body["error"]["message"], "tool not found");
        assert!(body.get("result").is_none());
    }
    assert_eq!(report["legacy"]["status"], 404);
    assert_eq!(report["controlsUnchanged"], true);
}

#[tokio::test]
async fn launched_provider_inspects_native_thread_only_through_injected_session_endpoint() {
    let private = tempfile::Builder::new()
        .prefix("sock-")
        .tempdir_in("/tmp")
        .expect("private test root");
    let root = private.path().join("host");
    fs::create_dir(&root).expect("Host directory");
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).expect("private Host");
    let executable = root.join("inspect-probe-agent.mjs");
    fs::write(&executable, PEER).expect("ACP probe");
    fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).expect("executable probe");
    let binding = ExternalProviderLaunchBinding::cursor(
        node_test_fixture::node_executable().expect("Node"),
        vec![executable.display().to_string()],
    )
    .expect("binding");
    let export = native_schema(&root).await;
    let inputs = || CollaborationRuntimeInputs {
        mcp_stdio_bridge: None,
        directory: root.clone(),
        codex_home: root.clone(),
        backend_socket: root.join("backend.sock"),
        mcp_bind: ([127, 0, 0, 1], 0).into(),
        native_schema: Some(export.clone()),
        peer_registry_directory: Some(root.join("peers")),
        remote_control_server_name: None,
        owner_human_id: None,
    };

    // The isolated fixture admits the seed create but cannot validate any HTTP bearer.
    let seed = CollaborationRuntime::start_isolated_fixture_without_central_auth(
        inputs(),
        vec![ExternalProviderStartup::Launch(Box::new(binding.clone()))],
    )
    .await
    .expect("seed runtime");
    let client = CollaborationClient::connect(&root, "inspect-seed", "1")
        .await
        .expect("seed client");
    let endpoint = |name: &str| EndpointRef {
        service_id: seed.service_id().clone(),
        endpoint_id: name.to_owned().try_into().expect("endpoint"),
    };
    let target = SessionRef {
        endpoint: endpoint("codex-local"),
        session_id: THREAD.to_owned().try_into().expect("thread"),
    };
    let actor = SessionRef {
        endpoint: endpoint("codex-local"),
        session_id: "inspect-caller".to_owned().try_into().expect("caller"),
    };
    let policy = ProviderRequestedPolicy {
        access: RouterAccess::WriteRestricted,
    };
    let cwd = || {
        root.display()
            .to_string()
            .try_into()
            .expect("working directory")
    };
    let operation_id = OperationId::generate();
    submit_provider_create(
        &client,
        ConversationCreateRequest {
            session_kind: None,
            endpoint: endpoint("cursor-local"),
            generation: None,
            operation_id: operation_id.clone(),
            work_roots: vec![],
            settings: Some(ProviderRequestedSettings {
                mode: Some("auto".into()),
                ..Default::default()
            }),
            working_directory: cwd(),
            created_by: actor.clone().into(),
            approver: actor.clone().into(),
            requested_policy: policy.clone(),
            target_machine_id: None,
            full_access_approval_id: None,
        },
    )
    .await
    .expect("seed create");
    let created = client
        .wait_for_provider_conversation_operation(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: 3_u32.try_into().expect("wait budget"),
        })
        .await
        .expect("create result");
    let ConversationOperationWaitOutput::Available {
        settlement:
            ConversationOperationSettlement::Created {
                target: provider, ..
            },
    } = created.output
    else {
        panic!("expected a created session");
    };
    drop(client);
    seed.shutdown().await.expect("stop seed");

    // Reload that same session with fresh injection and the Host token authenticator active.
    let listener = UnixListener::bind(root.join("backend.sock")).expect("native socket");
    let shutdown = CancellationToken::new();
    let backend = tokio::spawn(native_calls(listener, shutdown.clone()));
    let mut runtime = CollaborationRuntime::start_with_external_providers(
        inputs(),
        vec![ExternalProviderStartup::Launch(Box::new(binding))],
    )
    .await
    .expect("authenticated Host");
    let native = runtime
        .backend_ready(
            "2026-09-05T12:00:00Z"
                .to_owned()
                .try_into()
                .expect("fixture time"),
            Some(BackendSchemaEvidence {
                running_executable: export.executable(),
                export: &export,
            }),
        )
        .await
        .expect("publish backend");
    let client = CollaborationClient::connect(&root, "inspect-probe", "1")
        .await
        .expect("client");
    let inventory = client.list_endpoints().await.expect("endpoints");
    assert!(
        inventory
            .endpoints
            .iter()
            .any(|entry| entry.endpoint == target.endpoint
                && matches!(entry.availability, EndpointAvailability::Available { .. }))
    );
    let binding_generation = inventory
        .endpoints
        .iter()
        .find(|entry| entry.endpoint == provider.endpoint)
        .expect("same provider")
        .channels
        .iter()
        .find_map(|channel| match channel {
            ChannelDescription::ExternalProvider {
                binding_generation, ..
            } => Some(*binding_generation),
            _ => None,
        })
        .expect("live binding");
    let generation = Some(CodexGeneration {
        service_epoch: inventory.service_epoch,
        generation: binding_generation,
    });
    let loaded = submit_provider_load(
        &client,
        ConversationLoadRequest {
            target: provider.clone(),
            generation: generation.clone(),
            operation_id: OperationId::generate(),
            working_directory: cwd(),
            requested_by: actor.clone().into(),
            approver: actor.clone().into(),
            requested_policy: policy,
        },
    )
    .await
    .expect("reload probe");
    assert!(
        matches!(loaded, ConversationOperationResult::Completed { target: ref restored, .. } if restored == &provider),
        "{loaded:?}"
    );
    fs::write(
        root.join("target.json"),
        serde_json::to_vec(&target).expect("target JSON"),
    )
    .expect("seed target");
    let prompted = submit_provider_prompt(
        &client,
        ConversationPromptRequest {
            target: provider.clone(),
            generation,
            operation_id: OperationId::generate(),
            requested_by: actor.clone().into(),
            approver: actor.clone().into(),
            delivery: MessageDelivery::Auto,
            input_id: None,
            prompt: MessageContent::Agent {
                sender: actor,
                text: "inspect seeded thread"
                    .to_owned()
                    .try_into()
                    .expect("prompt"),
            },
        },
    )
    .await
    .expect("probe prompt");
    assert!(
        matches!(prompted, ConversationOperationResult::Completed { target: ref settled, .. } if settled == &provider),
        "{prompted:?}"
    );
    runtime.shutdown().await.expect("stop Host");
    shutdown.cancel();
    assert_eq!(
        backend.await.expect("native peer"),
        ["initialize", "initialized", "thread/read"]
    );
    assert_observations(&root, &target, &native);
}
