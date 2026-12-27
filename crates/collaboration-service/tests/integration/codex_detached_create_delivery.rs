//! A detached Codex ACP create keeps both its operation evidence and empty native binding.
use crate::native_permission_echo;
use codex_acp_adapter::{AcpConnectionInputs, AcpStoredSessions, serve_acp_connection};
use codex_native_integration::{NativePayloadSchemas, NativeSchemaBundle};
use collaboration_contracts::SessionDeliveryRoute;
use collaboration_contracts::SessionMessageDelivery;
use collaboration_protocol::{
    CodexGeneration, EndpointDescription, NonEmptyText, OperationId, SessionRef, UuidIdentity,
};
use collaboration_runtime::CodexAppServerDeliveryRoute;
use collaboration_runtime::CodexConversationOperationRecorder;
use collaboration_runtime::EndpointDirectory;
use collaboration_service::ApplicationFixture;

use collaboration_runtime::NativeControlBackend;
use collaboration_runtime::NativeGenerationGate;
use switchboard_session_store::ProviderOperationStore;

use collaboration_runtime::SessionDeliveryRouter;

use crate::served_api;
use collaboration_runtime::UnmaterializedThreadHolder;
use futures_util::{SinkExt, StreamExt};
use native_permission_echo::applied_router_sandbox;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap, future::Future, io, os::unix::fs::DirBuilderExt, pin::Pin, sync::Arc,
    time::Duration,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio_tungstenite::tungstenite::Message;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

struct EmptyStoredSessions;
impl AcpStoredSessions for EmptyStoredSessions {
    fn list(&self, _: Value) -> Pin<Box<dyn Future<Output = io::Result<Value>> + Send + '_>> {
        Box::pin(async { Ok(json!({"sessions":[]})) })
    }
}

async fn api_call(served: &served_api::ServedApi, tool: &str, params: Value) -> TestResult<Value> {
    Ok(tokio::time::timeout(Duration::from_secs(10), served.call(tool, params)).await??)
}

#[tokio::test]
async fn detached_create_records_target_and_starts_first_message_without_resume() -> TestResult {
    let operation_id = OperationId::generate();
    let root = std::path::PathBuf::from("/tmp")
        .join(format!("codex-detached-create-{}", operation_id.as_str()));
    std::fs::DirBuilder::new().mode(0o700).create(&root)?;
    let scratch_parent = root.join("scratch");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&scratch_parent)?;
    let scratch_scope = "session-00000000-0000-4000-8000-000000000099";
    let scratch = scratch_parent.join(scratch_scope);
    std::fs::DirBuilder::new().mode(0o700).create(&scratch)?;
    let socket_path = root.join("native.sock");
    let listener = tokio::net::UnixListener::bind(&socket_path)?;

    let service_id = UuidIdentity::try_from("00000000-0000-4000-8000-000000000001".to_owned())?;
    let service_link_id = String::from(service_id.clone());
    let generation: CodexGeneration =
        serde_json::from_value(json!({"serviceEpoch":service_id,"generation":1}))?;
    let target: SessionRef = serde_json::from_value(json!({
        "endpoint":{"serviceId":service_id,"endpointId":"codex-local"},
        "sessionId":"detached-thread"
    }))?;
    let mut definitions = serde_json::Map::new();
    for name in [
        "ThreadRead",
        "ThreadResume",
        "ThreadStart",
        "ThreadLoadedList",
        "ThreadTurnsList",
        "TurnStart",
        "TurnSteer",
        "TurnInterrupt",
        "ThreadQueueAdd",
    ] {
        definitions.insert(format!("{name}Params"), json!({"type":"object"}));
        definitions.insert(format!("{name}Response"), json!({"type":"object"}));
    }
    let bundle = NativeSchemaBundle::from_documents(BTreeMap::from([(
        "codex_app_server_protocol.schemas.json".to_owned(),
        serde_json::to_vec(&json!({"definitions":{"v2":definitions}}))?,
    )]))?;
    let schemas = Arc::new(NativePayloadSchemas::from_bundle(&bundle)?);
    let description: EndpointDescription = serde_json::from_value(json!({
        "endpoint":target.endpoint,"label":"Fixture Codex",
        "availability":{"state":"available","observedAt":"2026-09-24T00:00:00Z"},
        "channels":[{"kind":"nativeCodex","transport":"unixWebSocket","path":"native.sock",
            "schemaDigest":schemas.schema_digest(),"generation":generation}]
    }))?;
    let directory = EndpointDirectory::new(service_id.clone());
    directory.publish(description.clone())?;
    let gate = NativeGenerationGate::default();
    gate.activate(
        generation.clone(),
        socket_path.clone(),
        Some(Arc::clone(&schemas)),
    )?;
    let holder = Arc::new(UnmaterializedThreadHolder::new());
    let store = Arc::new(tokio::sync::Mutex::new(
        ProviderOperationStore::open(&root.join("operations.sqlite")).await?,
    ));
    let recorder = Arc::new(CodexConversationOperationRecorder::new(
        Arc::clone(&store),
        target.endpoint.clone(),
        NonEmptyText::try_from(root.join("codex-acp.sock").display().to_string())?,
    ));
    let backend_config = NativeControlBackend {
        account: None,
        endpoint: target.endpoint.clone(),
        gate,
        codex_home: root.clone(),
    };
    let route: Arc<dyn SessionDeliveryRoute> = Arc::new(CodexAppServerDeliveryRoute::new(
        service_id.clone(),
        directory,
        backend_config.clone(),
        Arc::clone(&holder),
    ));
    let delivery_router = Arc::new(SessionDeliveryRouter::new(vec![route]));
    let delivery: Arc<dyn SessionMessageDelivery> = delivery_router.clone();
    let identity =
        ApplicationFixture::new(&String::from(service_id.clone()), &String::from(service_id))?
            .with_endpoints(vec![description])?
            .with_native_backend(backend_config)?
            .with_provider_operation_store(Arc::clone(&store))
            .with_codex_conversation_recorder(Arc::clone(&recorder));
    let (native_started_tx, native_started_rx) = tokio::sync::oneshot::channel();
    let (release_native_tx, release_native_rx) = tokio::sync::oneshot::channel();
    let native = tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        let mut wire = tokio_tungstenite::accept_async(stream).await?;
        let mut native_started_tx = Some(native_started_tx);
        let mut release_native_rx = Some(release_native_rx);
        for expected in ["initialize", "initialized", "thread/start", "turn/start"] {
            let frame = tokio::time::timeout(Duration::from_secs(3), wire.next())
                .await?
                .ok_or("native connection closed")??;
            let request: Value = serde_json::from_str(frame.to_text()?)?;
            if request["method"] != expected {
                return Err::<(), Box<dyn std::error::Error + Send + Sync>>(
                    format!(
                        "unexpected native method: {} (expected {expected})",
                        request["method"]
                    )
                    .into(),
                );
            }
            if expected == "turn/start" {
                if request["params"]["threadId"] != "detached-thread" {
                    return Err(
                        format!("detached Control message used wrong thread: {request}").into(),
                    );
                }
                let push_id = request["params"]["clientUserMessageId"]
                    .as_str()
                    .ok_or("detached Control message omitted push id")?;
                let text = request["params"]["input"][0]["text"]
                    .as_str()
                    .ok_or("detached Control message omitted prepared line")?;
                if !text.contains("🧑 Owner (unverified) @")
                    || !text.contains("· \"hello\" ·")
                    || !text.ends_with(&format!("router://{service_link_id}/push/{push_id}"))
                {
                    return Err(format!("unexpected detached push line: {text}").into());
                }
            }
            if expected == "initialized" {
                continue;
            }
            if expected == "thread/start" {
                native_started_tx
                    .take()
                    .ok_or("start signal missing")?
                    .send(())
                    .map_err(|_| "start observer closed")?;
                release_native_rx
                    .take()
                    .ok_or("release receiver missing")?
                    .await?;
            }
            let result = match expected {
                "initialize" => json!({}),
                "thread/start" => json!({
                    "cwd":"/work","model":"gpt-5.6-sol","approvalPolicy":"on-request",
                    "approvalsReviewer":"auto_review",
                    "activePermissionProfile":{"id":"router-workspace-write","extends":":workspace"},
                    "sandbox":applied_router_sandbox(&request),
                    "thread":{"id":"detached-thread","cwd":"/work","turns":[]}
                }),
                _ => json!({"turn":{"id":"first-turn"}}),
            };
            wire.send(Message::Text(
                json!({"id":request["id"],"result":result})
                    .to_string()
                    .into(),
            ))
            .await?;
        }
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    });

    let (acp_client, acp_server) = tokio::net::UnixStream::pair()?;
    let serving_acp = tokio::spawn(serve_acp_connection(
        acp_server,
        AcpConnectionInputs {
            scratch_scopes: std::sync::Arc::new(codex_acp_adapter::test_support::recording_scratch_scopes::RecordingScratchScopes::default()),
            backend_path: socket_path.clone(),
            generation,
            schemas,
            stored_sessions: Arc::new(EmptyStoredSessions),
            holder: Arc::clone(&holder) as Arc<dyn codex_acp_adapter::UnmaterializedBindingStore>,
            recorder: recorder.clone(),
            retired: tokio_util::sync::CancellationToken::new(),
            closing: tokio_util::sync::CancellationToken::new(),
        },
    ));
    let (acp_read, mut acp_write) = acp_client.into_split();
    let mut acp_read = BufReader::new(acp_read);
    acp_write.write_all(b"{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"initialize\",\"params\":{\"protocolVersion\":1}}\n").await?;
    let mut line = String::new();
    tokio::time::timeout(Duration::from_secs(3), acp_read.read_line(&mut line)).await??;
    if serde_json::from_str::<Value>(&line)?["result"]["protocolVersion"] != 1 {
        return Err(format!("ACP initialization failed: {line}").into());
    }
    acp_write.write_all(format!("{}\n", json!({
        "jsonrpc":"2.0","id":2,"method":"session/new","params":{
            "cwd":"/work","mcpServers":[],"_meta":{"codexRouter":{
                "operationId":operation_id,"model":"gpt-5.6-sol","effort":"medium",
                "access":"workspace-write","scratchScope":scratch_scope,"scratchPath":scratch,
                "createdBy":target,"approver":target
            }}
        }
    })).as_bytes()).await?;
    tokio::time::timeout(Duration::from_secs(3), native_started_rx).await??;

    // The native mutation has begun, but its response has not arrived when the frontend leaves.
    drop(acp_read);
    drop(acp_write);
    tokio::time::timeout(Duration::from_secs(3), serving_acp).await???;
    release_native_tx
        .send(())
        .map_err(|_| "native response waiter closed")?;

    let served = served_api::ServedApi::start(identity)?;
    let waited = api_call(
        &served,
        "conversation_operation_wait",
        json!({"operationId":operation_id,"timeoutSeconds":3}),
    )
    .await?;
    if waited["result"]["operation"]["target"]["sessionId"] != "detached-thread"
        || waited["result"]["operation"]["reconciliation"] != "confirmed"
    {
        return Err(format!("detached create target not recorded: {waited}").into());
    }
    holder.drain_host_tasks().await;
    if !holder.contains("detached-thread") {
        return Err("detached create lost its empty native binding".into());
    }
    let item = uuid::Uuid::now_v7().to_string();
    let sent = delivery
        .deliver(
            collaboration_contracts::layer_zero::DeliveryRequest {
                payload: collaboration_contracts::layer_zero::PreparedPush {
                    push_id: item.clone().try_into()?,
                    line: collaboration_protocol::MessageText::try_from(format!(
                        "✉️ 🧑 Owner (unverified) @fixture · \"hello\" · router://{}/push/{item}",
                        String::from(target.endpoint.service_id.clone())
                    ))?,
                    load_policy: collaboration_contracts::LoadPolicy::LoadedOnly,
                },
                target,
                mode: collaboration_protocol::MessageDelivery::Auto,
                precondition: collaboration_contracts::DeliveryPrecondition::Unpinned,
                correlation: item.try_into()?,
                attempt: agent_automation::AttemptId::generate(),
            },
            &collaboration_contracts::UnstoredAttemptEvidenceSink,
        )
        .await?
        .into_receipt();
    if sent.outcome != collaboration_protocol::DeliveryOutcome::Started
        || !matches!(
            sent.client,
            Some(collaboration_protocol::DeliveryClientReceipt::CodexAppServer(_))
        )
        || holder.contains("detached-thread")
    {
        return Err(format!("first delivery did not start the native turn: {sent:?}").into());
    }
    served.stop().await?;
    native.await??;
    drop(store);
    for name in [
        "operations.sqlite",
        "operations.sqlite-wal",
        "operations.sqlite-shm",
        "native.sock",
    ] {
        let file = root.join(name);
        if file.exists() {
            std::fs::remove_file(file)?;
        }
    }
    std::fs::remove_dir(scratch)?;
    std::fs::remove_dir(scratch_parent)?;
    std::fs::remove_dir(root)?;
    Ok(())
}
