//! T-0257 Change 3 joined E2E proofs using the **real** `CodexAppServerNoticeAdapter` and
//! **real** `CodexAppServerDeliveryRoute`:
//! - (a) against a scripted Codex app-server over Unix WebSocket answering `thread not loaded`
//!   (`NativeThreadStatusReadError::Missing` -> `RoutePresence::NotFound` -> `NotHere`), and
//! - (b) with no Codex app-server at all (unactivated `NativeGenerationGate`, the default of
//!   `CompositeApprovalNoticeTestConfig`).
//!
//! Covers:
//! 1. Sleeping Lead of another program (Claude) wakes, reads & allows, helper goes on, in both
//!    (a) and (b), without Codex ever being contacted.
//! 2. Lead open in a Claude terminal receives the notice in both (a) and (b) before Codex, with
//!    nothing woken.
//! 3. Codex Lead (`StoredCredentialHarness::Codex`) with Codex down answers `Failed` (never
//!    silently lost as `NotHere`); with scripted Codex answering `thread not loaded`, answers
//!    `NotHere` (not `Failed`).

use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use approval_request_protocol::{HolderEnding, OfferedOptionId, PrivateEnding};
use codex_router_host::{
    ApprovalNoticeTier, CompositeApprovalNoticeTestConfig, LiveSessionOwnership,
    codex_approval_notice_tier_for_test, composite_approval_notice_delivery_port_for_test,
};
use collaboration_protocol::{
    CodexGeneration, EndpointDescription, EndpointId, EndpointRef, UuidIdentity,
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

use super::fixture::{TwoMacRemoteCreateStack, captured_tokens_for};
use super::parent_approval_support::{coordination, notices_answered};
use super::parent_notice_wake_cases::sleeping_parent;

const DECIDE_OP_SCRIPTED: &str = "019a0000-0000-7000-8000-00000000d291";
const DECIDE_OP_NO_CODEX: &str = "019a0000-0000-7000-8000-00000000d292";
const CODEX_CENTRAL_SESSION: &str = "019a0000-0000-7000-8000-00000000d293";
const CODEX_REQ_DOWN: &str = "019a0000-0000-7000-8000-00000000d294";
const CODEX_REQ_MISSING: &str = "019a0000-0000-7000-8000-00000000d295";
const TERMINAL_REQ_A: &str = "019a0000-0000-7000-8000-00000000d296";
const TERMINAL_REQ_B: &str = "019a0000-0000-7000-8000-00000000d297";

struct ScriptedCodexAppServer {
    _root: tempfile::TempDir,
    tier: ApprovalNoticeTier,
    connections: Arc<AtomicUsize>,
    stop: tokio_util::sync::CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl ScriptedCodexAppServer {
    fn start(clock: Arc<dyn router_clock::RuntimeClock>) -> Result<Self, String> {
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
        let tier = codex_approval_notice_tier_for_test(route, endpoint, clock);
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
                // Serve initialize -> initialized -> thread/read returning `thread not loaded`.
                let Some(Ok(Message::Text(init_text))) = socket.next().await else {
                    continue;
                };
                let Ok(init) = serde_json::from_str::<Value>(&init_text) else {
                    continue;
                };
                let Some(init_id) = init.get("id") else {
                    continue;
                };
                let _ = socket
                    .send(Message::Text(
                        json!({"id": init_id, "result": {}}).to_string().into(),
                    ))
                    .await;
                let _ = socket.next().await; // initialized notification
                let Some(Ok(Message::Text(read_text))) = socket.next().await else {
                    continue;
                };
                let Ok(read) = serde_json::from_str::<Value>(&read_text) else {
                    continue;
                };
                let Some(read_id) = read.get("id") else {
                    continue;
                };
                let thread_id = read
                    .pointer("/params/threadId")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown");
                let _ = socket
                    .send(Message::Text(
                        json!({
                            "id": read_id,
                            "error": {
                                "code": -32600,
                                "message": format!("thread not loaded: {thread_id}")
                            }
                        })
                        .to_string()
                        .into(),
                    ))
                    .await;
            }
        });
        Ok(Self {
            _root: root,
            tier,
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

fn build_real_composite(
    stack: &TwoMacRemoteCreateStack,
    codex: Option<ApprovalNoticeTier>,
    claude: Option<ApprovalNoticeTier>,
) -> Arc<dyn ApprovalNoticeDeliveryPort> {
    let slot = Arc::new(std::sync::OnceLock::new());
    let _ = slot.set(stack.mac_a.credentials.clone());
    composite_approval_notice_delivery_port_for_test(CompositeApprovalNoticeTestConfig {
        machine: stack.mac_a.machine_id.clone(),
        credentials: slot,
        supervisor: stack.mac_a.supervisor.clone(),
        store: Arc::downgrade(&stack.mac_a.store),
        ownership: stack.mac_a.ownership.clone(),
        pauses: None,
        codex,
        claude,
        fallback: None,
    })
}

async fn try_seed_codex_credential(
    stack: &TwoMacRemoteCreateStack,
) -> Result<CentralSessionId, String> {
    let central_id: CentralSessionId = CODEX_CENTRAL_SESSION
        .parse()
        .map_err(|err| format!("{err:?}"))?;
    let write = SessionCredentialWrite::new(
        central_id.clone(),
        stack.mac_a.machine_id.clone(),
        stack.central.organization_id.as_str().to_owned(),
        "019a0000-0000-7000-8000-00000000ee01".to_owned(),
        stack.workspace_a.clone(),
        StoredCredentialHarness::Codex,
        String::from(stack.mac_a.endpoint.service_id.clone()),
        "codex-local".to_owned(),
        "codex-thread-missing"
            .parse()
            .map_err(|err| format!("{err:?}"))?,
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
async fn real_codex_adapter_scripted_missing_and_no_codex_wake_other_program_and_reach_terminal() {
    // Subcase (a): Real CodexAppServerNoticeAdapter pointed at a scripted Unix WS app-server
    // that answers `thread not loaded` (`Missing`).
    {
        let stack = TwoMacRemoteCreateStack::start().await;
        let scripted = ScriptedCodexAppServer::start(stack.clock.clone()).unwrap();
        let (_parent, local, mut holder, child) = sleeping_parent(&stack).await;
        let parent_central = super::parent_approval_support::parent_proof(&stack, &_parent)
            .await
            .central_session_id;
        let tap = stack.mac_a.prompt_tap();

        // Terminal open in Claude: terminal receives BEFORE Codex; scripted Codex gets 0 hits.
        let received = Arc::new(AtomicUsize::new(0));
        let received_counter = received.clone();
        let terminal: ApprovalNoticeTier = Arc::new(move |_, _, _| {
            received_counter.fetch_add(1, Ordering::SeqCst);
            Box::pin(std::future::ready(ApprovalNoticeDelivery::Received))
        });
        let terminal_port =
            build_real_composite(&stack, Some(scripted.tier.clone()), Some(terminal));
        stack
            .mac_a
            .ownership
            .set(LiveSessionOwnership::LiveWritable);
        let term_req: ApprovalRequestId = TERMINAL_REQ_A.parse().unwrap();
        assert_eq!(
            terminal_port
                .deliver_notice(parent_central.clone(), term_req)
                .await,
            ApprovalNoticeDelivery::Received
        );
        assert_eq!(received.load(Ordering::SeqCst), 1);
        assert!(tap.none_waiting().await);
        assert_eq!(scripted.connection_count(), 0);

        // Sleeping Claude Lead woken THROUGH `wake_port` (real scripted Codex adapter):
        // hold Mac A's default notice port so `wake_port` itself performs the wake!
        stack.mac_a.ownership.set(LiveSessionOwnership::NotLive);
        stack.mac_a.notice_hold.close();
        let wake_port = build_real_composite(&stack, Some(scripted.tier.clone()), None);
        let req_id = holder.raise(&child, 1).await;
        stack.mac_a.notice_hold.until_arrived(1).await;
        assert_eq!(
            wake_port
                .deliver_notice(parent_central.clone(), req_id.clone())
                .await,
            ApprovalNoticeDelivery::Kept
        );
        let prompt = tap.next().await;
        assert_eq!(prompt.session_id, local);
        assert!(prompt.text.contains(req_id.as_str()));
        prompt.release().await;
        assert_eq!(scripted.connection_count(), 0);
        // Release the held Mac A link notice so Central finishes its pending call cleanly.
        stack.mac_a.notice_hold.release();
        let held_prompt = tap.next().await;
        held_prompt.release().await;
        notices_answered(&stack, 1).await;

        let bearers = captured_tokens_for(&stack.mac_a.capture_path, &local);
        let bearer = bearers.last().unwrap().clone();
        let read = coordination(
            &stack,
            Some(&bearer),
            "approval_read",
            json!({"requestId": req_id}),
        )
        .await;
        assert_eq!(read.returned()["kind"], "request");
        let (decide, ending) = tokio::join!(
            coordination(
                &stack,
                Some(&bearer),
                "approval_decide",
                json!({
                    "operationId": DECIDE_OP_SCRIPTED,
                    "requestId": req_id,
                    "answer": {"kind": "approval", "optionId": 1}
                }),
            ),
            holder.take_ending(),
        );
        assert_eq!(decide.returned()["kind"], "savedDecision");
        assert_eq!(ending.request_id(), &req_id);
        assert!(matches!(
            ending.ending(),
            PrivateEnding::ProviderApproval {
                ending: HolderEnding::Decided { answer, .. }
            } if *answer == OfferedOptionId::new(1).unwrap()
        ));

        // Codex-program Lead against scripted app-server answering `thread not loaded`:
        // real CodexAppServerNoticeAdapter connects, reads `Missing` -> `NotFound` -> `NotHere`.
        let codex_central = try_seed_codex_credential(&stack).await.unwrap();
        let missing_req: ApprovalRequestId = CODEX_REQ_MISSING.parse().unwrap();
        assert_eq!(
            wake_port.deliver_notice(codex_central, missing_req).await,
            ApprovalNoticeDelivery::NotHere
        );
        assert_eq!(scripted.connection_count(), 1);

        drop(holder);
        scripted.close().await;
        stack.close().await;
    }

    // Subcase (b): No Codex at all (real CodexAppServerNoticeAdapter with unactivated
    // NativeGenerationGate — the default of CompositeApprovalNoticeTestConfig).
    {
        let stack = TwoMacRemoteCreateStack::start().await;
        let (_parent, local, mut holder, child) = sleeping_parent(&stack).await;
        let parent_central = super::parent_approval_support::parent_proof(&stack, &_parent)
            .await
            .central_session_id;
        let tap = stack.mac_a.prompt_tap();

        // Lead open in Claude terminal with no Codex: terminal runs BEFORE Codex and gets it.
        let received = Arc::new(AtomicUsize::new(0));
        let received_counter = received.clone();
        let terminal: ApprovalNoticeTier = Arc::new(move |_, _, _| {
            received_counter.fetch_add(1, Ordering::SeqCst);
            Box::pin(std::future::ready(ApprovalNoticeDelivery::Received))
        });
        let terminal_port = build_real_composite(&stack, None, Some(terminal));
        let term_req: ApprovalRequestId = TERMINAL_REQ_B.parse().unwrap();
        assert_eq!(
            terminal_port.deliver_notice(parent_central, term_req).await,
            ApprovalNoticeDelivery::Received
        );
        assert_eq!(received.load(Ordering::SeqCst), 1);
        assert!(tap.none_waiting().await);

        // Sleeping Claude Lead with default real (no-Codex) adapter on Mac A: wakes, allows,
        // and helper unblocks.
        let req_id = holder.raise(&child, 2).await;
        notices_answered(&stack, 1).await;
        let prompt = tap.next().await;
        assert_eq!(prompt.session_id, local);
        assert!(prompt.text.contains(req_id.as_str()));
        prompt.release().await;

        let bearers = captured_tokens_for(&stack.mac_a.capture_path, &local);
        let bearer = bearers.last().unwrap().clone();
        let (decide, ending) = tokio::join!(
            coordination(
                &stack,
                Some(&bearer),
                "approval_decide",
                json!({
                    "operationId": DECIDE_OP_NO_CODEX,
                    "requestId": req_id,
                    "answer": {"kind": "approval", "optionId": 1}
                }),
            ),
            holder.take_ending(),
        );
        assert_eq!(decide.returned()["kind"], "savedDecision");
        assert_eq!(ending.request_id(), &req_id);
        assert!(matches!(
            ending.ending(),
            PrivateEnding::ProviderApproval {
                ending: HolderEnding::Decided { answer, .. }
            } if *answer == OfferedOptionId::new(1).unwrap()
        ));

        // Codex-program Lead with Codex down (unactivated gate): returns Failed, NOT NotHere!
        let codex_central = try_seed_codex_credential(&stack).await.unwrap();
        let down_port = build_real_composite(&stack, None, None);
        let down_req: ApprovalRequestId = CODEX_REQ_DOWN.parse().unwrap();
        assert_eq!(
            down_port.deliver_notice(codex_central, down_req).await,
            ApprovalNoticeDelivery::Failed
        );

        drop(holder);
        stack.close().await;
    }
}
