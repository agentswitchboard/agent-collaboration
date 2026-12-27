//! T-0257 Change 3 + Change 4 joined E2E proofs through the **one shared composite assembly**
//! (`CompositeApprovalNoticeDeliveryPort::assemble`) using ONLY real parts' inputs (real
//! `CodexAppServerDeliveryRoute`, real `ClaudeCodeSessionRegistry` directory on disk with an
//! unreadable live Claude record `<pid>.json`, real `ClaudePeerMessageWriter`):
//!
//! One joined case for EACH of the four programs (`Claude`, `Codex`, `Cursor`, `Antigravity`),
//! with an unreadable live Claude record lying in the registry folder and Codex once UP
//! (scripted Unix WebSocket app-server) and once DOWN (unactivated `NativeGenerationGate`).

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use approval_request_protocol::{HolderEnding, OfferedOptionId, PrivateEnding};
use codex_router_host::{
    CompositeApprovalNoticeTestConfig, composite_approval_notice_delivery_port_for_test,
};
use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    CodexGeneration, ConversationOperationSettlement, ConversationReopenRequest,
    EndpointDescription, EndpointId, EndpointRef, OperationId, ProviderKind, SessionRef,
    UuidIdentity,
};
use collaboration_runtime::{
    CodexAppServerDeliveryRoute, EndpointDirectory, NativeControlBackend, NativeGenerationGate,
    UnmaterializedThreadHolder,
};
use futures_util::{SinkExt as _, StreamExt as _};
use router_clock::RuntimeClock as _;
use serde_json::{Value, json};
use switchboard_credentials_store::{SessionCredentialWrite, StoredCredentialHarness};
use switchboard_message_system::approval_notice_driver::{
    ApprovalNoticeDelivery, ApprovalNoticeDeliveryPort,
};
use tokio_tungstenite::tungstenite::Message;
use workspace_ids::{ApprovalRequestId, CentralSessionId};

use super::fixture::{
    RecordingClaudePeerWriter, TwoMacRemoteCreateStack, captured_tokens_for, clear_claude_peers,
    seed_unreadable_claude_peer, seed_writable_claude_peer,
};
use super::parent_approval_probes::wait_for_active_wait_since;
use super::parent_approval_support::{
    ChildHolder, close_parent_session, coordination, parent_operator, parent_proof,
    wait_for_parent_operation,
};

struct ScriptedCodexAppServer {
    _root: tempfile::TempDir,
    route: Arc<CodexAppServerDeliveryRoute>,
    endpoint: EndpointRef,
    connections: Arc<AtomicUsize>,
    stop: tokio_util::sync::CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl ScriptedCodexAppServer {
    fn start(live_thread_id: Option<&'static str>) -> Result<Self, String> {
        let root = tempfile::tempdir().map_err(|err| format!("{err:?}"))?;
        let socket_path = root.path().join("native.sock");
        let listener =
            tokio::net::UnixListener::bind(&socket_path).map_err(|err| format!("{err:?}"))?;
        let service_id = UuidIdentity::try_from("00000000-0000-4000-8000-000000000001".to_owned())
            .map_err(|err| format!("{err:?}"))?;
        let endpoint = EndpointRef {
            service_id: service_id.clone(),
            endpoint_id: EndpointId::try_from("codex-local".to_owned())
                .map_err(|err| format!("{err:?}"))?,
        };
        let generation: CodexGeneration =
            serde_json::from_value(json!({"serviceEpoch": service_id, "generation": 1}))
                .map_err(|err| format!("{err:?}"))?;
        let mut definitions = serde_json::Map::new();
        for name in [
            "ThreadRead",
            "ThreadResume",
            "ThreadStart",
            "ThreadTurnsList",
            "ThreadLoadedList",
            "TurnStart",
            "TurnSteer",
            "TurnInterrupt",
            "ThreadQueueAdd",
        ] {
            definitions.insert(format!("{name}Params"), json!({"type":"object"}));
            definitions.insert(format!("{name}Response"), json!({"type":"object"}));
        }
        let bundle =
            codex_native_integration::NativeSchemaBundle::from_documents(BTreeMap::from([(
                "codex_app_server_protocol.schemas.json".to_owned(),
                serde_json::to_vec(&json!({"definitions":{"v2":definitions}}))
                    .map_err(|err| format!("{err:?}"))?,
            )]))
            .map_err(|err| format!("{err:?}"))?;
        let schemas = Arc::new(
            codex_native_integration::NativePayloadSchemas::from_bundle(&bundle)
                .map_err(|err| format!("{err:?}"))?,
        );
        let description: EndpointDescription = serde_json::from_value(json!({
            "endpoint": endpoint,
            "label": "Scripted Codex",
            "availability": {"state": "available", "observedAt": "2026-12-27T00:00:00Z"},
            "channels": [{
                "kind": "nativeCodex",
                "transport": "unixWebSocket",
                "path": "native.sock",
                "schemaDigest": schemas.schema_digest(),
                "generation": generation
            }]
        }))
        .map_err(|err| format!("{err:?}"))?;
        let directory = EndpointDirectory::new(service_id.clone());
        directory
            .publish(description)
            .map_err(|err| format!("{err:?}"))?;
        let gate = NativeGenerationGate::default();
        gate.activate(generation, socket_path, Some(schemas))
            .map_err(|err| format!("{err:?}"))?;
        let route = Arc::new(CodexAppServerDeliveryRoute::new(
            service_id,
            directory,
            NativeControlBackend {
                endpoint: endpoint.clone(),
                gate,
                codex_home: root.path().to_owned(),
            },
            Arc::new(UnmaterializedThreadHolder::new()),
        ));
        let connections = Arc::new(AtomicUsize::new(0));
        let stop = tokio_util::sync::CancellationToken::new();
        let counter = connections.clone();
        let cancel = stop.clone();
        let task = tokio::spawn(async move {
            loop {
                let accepted = tokio::select! {
                    () = cancel.cancelled() => break,
                    res = listener.accept() => res,
                };
                let Ok((stream, _)) = accepted else { break };
                counter.fetch_add(1, Ordering::SeqCst);
                let Ok(mut socket) = tokio_tungstenite::accept_async(stream).await else {
                    continue;
                };
                while let Some(Ok(Message::Text(text))) = socket.next().await {
                    let Ok(msg) = serde_json::from_str::<Value>(&text) else {
                        break;
                    };
                    let Some(id) = msg.get("id") else {
                        continue; // notification (initialized)
                    };
                    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
                    let reply = match method {
                        "initialize" => json!({"id": id, "result": {}}),
                        "thread/read" => {
                            let tid = msg
                                .pointer("/params/threadId")
                                .and_then(Value::as_str)
                                .unwrap_or("unknown");
                            if live_thread_id == Some(tid) {
                                json!({"id": id, "result": {"thread": {"id": tid, "status": {"type": "idle"}}}})
                            } else {
                                json!({"id": id, "error": {"code": -32600, "message": format!("thread not loaded: {tid}")}})
                            }
                        }
                        "turn/start" => json!({"id": id, "result": {"turn": {"id": "turn-1"}}}),
                        _ => json!({"id": id, "result": {}}),
                    };
                    let _ = socket.send(Message::Text(reply.to_string().into())).await;
                }
            }
        });
        Ok(Self {
            _root: root,
            route,
            endpoint,
            connections,
            stop,
            task,
        })
    }

    fn connection_count(&self) -> usize {
        self.connections.load(Ordering::SeqCst)
    }

    async fn close(self) {
        self.stop.cancel();
        let _ = self.task.await;
    }
}

fn assemble_port(
    stack: &TwoMacRemoteCreateStack,
    codex: Option<(Arc<CodexAppServerDeliveryRoute>, EndpointRef)>,
) -> Result<
    (
        Arc<dyn ApprovalNoticeDeliveryPort>,
        Arc<RecordingClaudePeerWriter>,
    ),
    String,
> {
    let slot = Arc::new(std::sync::OnceLock::new());
    let _ = slot.set(stack.mac_a.credentials.clone());
    let writer = RecordingClaudePeerWriter::new();
    let port =
        composite_approval_notice_delivery_port_for_test(CompositeApprovalNoticeTestConfig {
            machine: stack.mac_a.machine_id.clone(),
            credentials: slot,
            supervisor: stack.mac_a.supervisor.clone(),
            store: Arc::downgrade(&stack.mac_a.store),
            ownership: stack.mac_a.ownership.clone(),
            pauses: None,
            codex,
            claude_registry_dir: stack.mac_a.peer_registry_dir.clone(),
            claude_writer: Some(writer.clone()),
            fallback: None,
        })?;
    Ok((port, writer))
}

async fn try_reopen(
    stack: &TwoMacRemoteCreateStack,
    target: &SessionRef,
    op: &str,
) -> Result<(), String> {
    let operation_id = OperationId::try_from(op.to_owned()).map_err(|err| format!("{err:?}"))?;
    stack
        .mac_a
        .supervisor
        .reopen(ConversationReopenRequest {
            operation_id: operation_id.clone(),
            target: target.clone(),
            generation: None,
            requested_by: parent_operator(),
            approver: parent_operator(),
        })
        .await
        .map_err(|err| format!("{err:?}"))?;
    let settlement = wait_for_parent_operation(stack, operation_id).await;
    assert!(
        matches!(&settlement, ConversationOperationSettlement::Reopened { target: r } if r == target),
        "{settlement:?}"
    );
    Ok(())
}

async fn sleeping_parent_for(
    stack: &TwoMacRemoteCreateStack,
    provider: ProviderKind,
    ops: (&str, &str, &str),
) -> Result<
    (
        SessionRef,
        CentralSessionId,
        String,
        ChildHolder,
        CentralSessionId,
    ),
    String,
> {
    let endpoint = EndpointRef {
        service_id: stack.mac_a.endpoint.service_id.clone(),
        endpoint_id: EndpointId::try_from(provider.canonical_endpoint_id().to_owned())
            .map_err(|err| format!("{err:?}"))?,
    };
    let (parent, parent_central, _) = stack
        .mac_a
        .start_operator_session_on(
            endpoint,
            ops.0,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let local = String::from(parent.session_id.clone());
    let proof = parent_proof(stack, &parent).await;
    assert_eq!(proof.central_session_id, parent_central);
    let mut holder = ChildHolder::open(stack).await;
    let child = holder.delegate_of(stack, &parent_central).await;
    close_parent_session(stack, &parent, ops.1).await;
    try_reopen(stack, &parent, ops.2).await?;
    Ok((parent, parent_central, local, holder, child))
}

async fn assert_allow_unblocks(
    stack: &TwoMacRemoteCreateStack,
    local: &str,
    holder: &mut ChildHolder,
    req_id: &ApprovalRequestId,
    decide_op: &str,
) -> Result<(), String> {
    let bearers = captured_tokens_for(&stack.mac_a.capture_path, local);
    let bearer = bearers
        .last()
        .ok_or_else(|| "missing restored bearer".to_owned())?
        .clone();
    let read = coordination(
        stack,
        Some(&bearer),
        "approval_read",
        json!({"requestId": req_id}),
    )
    .await;
    assert_eq!(read.returned()["kind"], "request");
    let (decide, ending) = tokio::join!(
        coordination(
            stack,
            Some(&bearer),
            "approval_decide",
            json!({
                "operationId": decide_op,
                "requestId": req_id,
                "answer": {"kind": "approval", "optionId": 1}
            }),
        ),
        holder.take_ending(),
    );
    assert_eq!(decide.returned()["kind"], "savedDecision");
    assert_eq!(ending.request_id(), req_id);
    let option_one = OfferedOptionId::new(1).map_err(|err| format!("{err:?}"))?;
    assert!(matches!(
        ending.ending(),
        PrivateEnding::ProviderApproval {
            ending: HolderEnding::Decided { answer, .. }
        } if *answer == option_one
    ));
    Ok(())
}

async fn try_seed_codex_credential(
    stack: &TwoMacRemoteCreateStack,
    central_str: &str,
    thread_id: &str,
) -> Result<CentralSessionId, String> {
    let central_id: CentralSessionId = central_str.parse().map_err(|err| format!("{err:?}"))?;
    let write = SessionCredentialWrite::new(
        central_id.clone(),
        stack.mac_a.machine_id.clone(),
        stack.central.organization_id.as_str().to_owned(),
        "019a0000-0000-7000-8000-00000000ee01".to_owned(),
        stack.workspace_a.clone(),
        StoredCredentialHarness::Codex,
        String::from(stack.mac_a.endpoint.service_id.clone()),
        "codex-local".to_owned(),
        thread_id.parse().map_err(|err| format!("{err:?}"))?,
        vec![1, 2, 3, 4],
    )
    .map_err(|err| format!("{err:?}"))?;
    stack
        .mac_a
        .credentials
        .lock()
        .await
        .save_session_credential(&write, stack.clock.utc_now().timestamp_millis())
        .await
        .map_err(|err| format!("{err:?}"))?;
    Ok(central_id)
}

#[tokio::test]
async fn claude_lead_retries_across_unreadable_terminal_record_and_wakes_once_absent_with_or_without_codex()
 {
    for codex_up in [true, false] {
        let stack = TwoMacRemoteCreateStack::start().await;
        let scripted = if codex_up {
            Some(ScriptedCodexAppServer::start(None).unwrap())
        } else {
            None
        };
        let (_parent, parent_central, local, mut holder, child) = sleeping_parent_for(
            &stack,
            ProviderKind::ClaudeCode,
            (
                "019a0000-0000-7000-8000-00000000c101",
                "019a0000-0000-7000-8000-00000000c102",
                "019a0000-0000-7000-8000-00000000c103",
            ),
        )
        .await
        .unwrap();
        let tap = stack.mac_a.prompt_tap();
        stack.mac_a.notice_hold.close();
        let codex_arg = scripted
            .as_ref()
            .map(|s| (s.route.clone(), s.endpoint.clone()));
        let (port, writer) = assemble_port(&stack, codex_arg).unwrap();

        // Unreadable live Claude record in the registry folder:
        // Claude Lead is kept (NOT NotKnown, NOT Failed), waits 15 s without loading,
        // re-checks at 15 s (still unreadable -> STILL does NOT load, parks 30 s), and
        // Codex is never contacted.
        seed_unreadable_claude_peer(&stack.mac_a.peer_registry_dir);
        let req_id = holder.raise(&child, 1).await;
        stack.mac_a.notice_hold.until_arrived(1).await;
        let start = stack.clock.monotonic_now();
        let cp_initial = stack.clock.wait_checkpoint();
        assert_eq!(
            port.deliver_notice(parent_central.clone(), req_id.clone())
                .await,
            ApprovalNoticeDelivery::Kept
        );
        let _ = wait_for_active_wait_since(
            &stack.clock,
            cp_initial,
            start.after(Duration::from_secs(15)),
        )
        .await;
        assert!(tap.none_waiting().await);
        let cp_retry = stack.clock.wait_checkpoint();
        stack.clock.advance(Duration::from_secs(15)).unwrap();
        let _ = wait_for_active_wait_since(
            &stack.clock,
            cp_retry,
            start.after(Duration::from_secs(45)),
        )
        .await;
        assert!(tap.none_waiting().await, "must not load while unreadable");

        // Clear unreadable record -> terminal now confirms Absent -> retry loads and unblocks!
        clear_claude_peers(&stack.mac_a.peer_registry_dir);
        stack.clock.advance(Duration::from_secs(30)).unwrap();
        let prompt = tap.next().await;
        assert_eq!(prompt.session_id, local);
        assert!(prompt.text.contains(req_id.as_str()));
        prompt.release().await;
        assert_allow_unblocks(
            &stack,
            &local,
            &mut holder,
            &req_id,
            "019a0000-0000-7000-8000-00000000c104",
        )
        .await
        .unwrap();

        // Also prove a real writable Claude terminal on disk receives directly without Codex.
        seed_writable_claude_peer(&stack.mac_a.peer_registry_dir, "term-claude-only");
        let term_central: CentralSessionId =
            "019a0000-0000-7000-8000-00000000c105".parse().unwrap();
        let term_write = SessionCredentialWrite::new(
            term_central.clone(),
            stack.mac_a.machine_id.clone(),
            stack.central.organization_id.as_str().to_owned(),
            "019a0000-0000-7000-8000-00000000ee02".to_owned(),
            stack.workspace_a.clone(),
            StoredCredentialHarness::Claude,
            String::from(stack.mac_a.endpoint.service_id.clone()),
            "claude-local".to_owned(),
            "term-claude-only".parse().unwrap(),
            vec![1, 2, 3, 4],
        )
        .unwrap();
        stack
            .mac_a
            .credentials
            .lock()
            .await
            .save_session_credential(&term_write, stack.clock.utc_now().timestamp_millis())
            .await
            .unwrap();
        let term_req: ApprovalRequestId = "019a0000-0000-7000-8000-00000000c106".parse().unwrap();
        assert_eq!(
            port.deliver_notice(term_central, term_req).await,
            ApprovalNoticeDelivery::Received
        );
        assert_eq!(writer.received_prompts().len(), 1);
        if let Some(s) = scripted {
            assert_eq!(s.connection_count(), 0, "Claude must never contact Codex");
            s.close().await;
        }
        stack.mac_a.notice_hold.release();
        let _ = tap.next().await.release().await;
        drop(holder);
        stack.close().await;
    }
}

#[tokio::test]
async fn codex_lead_ignores_unreadable_claude_record_and_answers_received_not_here_or_failed() {
    let stack = TwoMacRemoteCreateStack::start().await;
    seed_unreadable_claude_peer(&stack.mac_a.peer_registry_dir);

    let live_central = try_seed_codex_credential(
        &stack,
        "019a0000-0000-7000-8000-00000000c201",
        "codex-thread-live",
    )
    .await
    .unwrap();
    let missing_central = try_seed_codex_credential(
        &stack,
        "019a0000-0000-7000-8000-00000000c202",
        "codex-thread-missing",
    )
    .await
    .unwrap();

    // Codex UP: live thread receives (Received); missing thread answers NotHere (NotFound).
    let scripted = ScriptedCodexAppServer::start(Some("codex-thread-live")).unwrap();
    let (port_up, _) = assemble_port(
        &stack,
        Some((scripted.route.clone(), scripted.endpoint.clone())),
    )
    .unwrap();
    let r1: ApprovalRequestId = "019a0000-0000-7000-8000-00000000c203".parse().unwrap();
    assert_eq!(
        port_up.deliver_notice(live_central.clone(), r1).await,
        ApprovalNoticeDelivery::Received
    );
    let r2: ApprovalRequestId = "019a0000-0000-7000-8000-00000000c204".parse().unwrap();
    assert_eq!(
        port_up.deliver_notice(missing_central, r2).await,
        ApprovalNoticeDelivery::NotHere
    );
    assert!(scripted.connection_count() >= 2);
    scripted.close().await;

    // Codex DOWN (unactivated gate): returns Failed (never silently lost as NotHere).
    let (port_down, _) = assemble_port(&stack, None).unwrap();
    let r3: ApprovalRequestId = "019a0000-0000-7000-8000-00000000c205".parse().unwrap();
    assert_eq!(
        port_down.deliver_notice(live_central, r3).await,
        ApprovalNoticeDelivery::Failed
    );

    stack.close().await;
}

#[tokio::test]
async fn cursor_and_antigravity_leads_wake_immediately_past_unreadable_claude_record_with_or_without_codex()
 {
    for provider in [ProviderKind::Cursor, ProviderKind::Antigravity] {
        for codex_up in [true, false] {
            let stack = TwoMacRemoteCreateStack::start_with_all_providers().await;
            let scripted = if codex_up {
                Some(ScriptedCodexAppServer::start(None).unwrap())
            } else {
                None
            };
            let (_parent, parent_central, local, mut holder, child) = sleeping_parent_for(
                &stack,
                provider,
                (
                    "019a0000-0000-7000-8000-00000000c301",
                    "019a0000-0000-7000-8000-00000000c302",
                    "019a0000-0000-7000-8000-00000000c303",
                ),
            )
            .await
            .unwrap();
            // Unreadable live Claude record sitting in the registry folder!
            seed_unreadable_claude_peer(&stack.mac_a.peer_registry_dir);
            let tap = stack.mac_a.prompt_tap();
            stack.mac_a.notice_hold.close();
            let codex_arg = scripted
                .as_ref()
                .map(|s| (s.route.clone(), s.endpoint.clone()));
            let (port, _) = assemble_port(&stack, codex_arg).unwrap();

            let req_id = holder.raise(&child, 1).await;
            stack.mac_a.notice_hold.until_arrived(1).await;
            assert_eq!(
                port.deliver_notice(parent_central, req_id.clone()).await,
                ApprovalNoticeDelivery::Kept
            );
            // Wakes IMMEDIATELY without waiting on the unreadable Claude folder or Codex!
            let prompt = tap.next().await;
            assert_eq!(prompt.session_id, local);
            assert!(prompt.text.contains(req_id.as_str()));
            prompt.release().await;
            assert_allow_unblocks(
                &stack,
                &local,
                &mut holder,
                &req_id,
                "019a0000-0000-7000-8000-00000000c304",
            )
            .await
            .unwrap();
            if let Some(s) = scripted {
                assert_eq!(
                    s.connection_count(),
                    0,
                    "{provider:?} must never contact Codex"
                );
                s.close().await;
            }
            stack.mac_a.notice_hold.release();
            let _ = tap.next().await.release().await;
            drop(holder);
            stack.close().await;
        }
    }
}
