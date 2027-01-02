//! Reopen the recipient's SQLite queue before driving the shipping handover workers.
use super::*;
use crate::provider_startup_composition::codex_socket::{Host, THREAD};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use switchboard_machine_core_store::{
    DirectHandoff, NewOutboxItem, OutboxAccepted, OutboxInsert, OutboxQueuedWrite, OutboxStorage,
    OutboxWriteOutcome, WakeHandoff,
};
use tokio_tungstenite::tungstenite::Message;
use workspace_model::central_mail::{MessageBody, MessageRecord};
use workspace_model::{Caller, central_mail::SendMessageRequest};

const DIRECT: &str = "019f0000-0000-7000-8000-00000000ed11";
const WAKE: &str = "019f0000-0000-7000-8000-00000000ed12";

// Central may repeat the same offer if the sender lost the acknowledgement.
fn offer_for(write: &OutboxQueuedWrite) -> ValidatedDeliveryOffer {
    let OutboxQueuedWrite::SendMessage { message, .. } = write else {
        panic!("expected a direct write")
    };
    let direct = DirectOfferMessage {
        message_id: DIRECT.parse().unwrap(),
        sender: MessageSender::Central,
        target: message.to.clone(),
        body: DirectOfferBody::Direct {
            body: message.body.clone(),
            delivery: message.delivery,
            reply_to: message.reply_to.clone(),
        },
        state: MessageState::Queued,
        source: None,
    };
    ValidatedDeliveryOffer::new(
        Box::new(DeliveryMessage::Direct(direct)),
        Some(TimeLeft::try_from(900_000_u32).unwrap()),
    )
    .unwrap()
}

async fn claim(
    store: &mut MachineLocalOutbox,
    now: i64,
) -> switchboard_machine_core_store::StoredOutboxWrite {
    let batch = store
        .claim_next_batch(now, 2, now, now, &Default::default())
        .await
        .unwrap()
        .healthy;
    assert!(batch.ended.is_empty());
    assert_eq!(batch.writes.len(), 1);
    batch.writes.into_iter().next().unwrap()
}

async fn seed(path: &std::path::Path, clock: Arc<router_clock::ManualClock>, target: &SessionRef) {
    let now = clock.utc_now().timestamp_millis();
    let request: workspace_ids::RequestId = "019f0000-0000-7000-8000-00000000ed15".parse().unwrap();
    let item = NewOutboxItem {
        request: request.clone(),
        caller: Caller::Session(mail_target_for(
            MACHINE,
            "019f0000-0000-7000-8000-00000000ed16",
        )),
        payload: OutboxQueuedWrite::SendMessage {
            request_id: request.clone(),
            message: SendMessageRequest {
                to: target.clone(),
                body: "Direct after restart".to_owned().try_into().unwrap(),
                delivery: MessageDelivery::Auto,
                reply_to: None,
            },
        },
        flush_at_ms: now,
        notify_sender: false,
    };
    let mut sender = MachineLocalOutbox::new(MachineLocalStore::open(path).await.unwrap());
    assert_eq!(
        sender.insert(&item, now).await.unwrap(),
        OutboxInsert::Stored
    );
    let original = claim(&mut sender, now).await;
    assert_eq!(original.request, request);
    assert!(
        sender
            .return_unanswered(&[request], now)
            .await
            .unwrap()
            .healthy
            .is_empty()
    );
    let mut inbox = RecipientInbox::new(
        InboxStore::new(MachineLocalStore::open(path).await.unwrap()),
        target.machine_id.clone(),
        Arc::new(AllKnownDirectory),
        clock.clone(),
    );
    let wake = MessageRecord::queued_central(
        WAKE.parse().unwrap(),
        target.clone(),
        MessageBody::Wake {
            wake_id: "019f0000-0000-7000-8000-00000000ed13".parse().unwrap(),
            text: "Wake after a restart".to_owned().try_into().unwrap(),
            delivery: Some(MessageDelivery::Auto),
            generation_guard: None,
        },
        clock.utc_now(),
    );
    for offer in [
        offer_for(&original.payload),
        ValidatedDeliveryOffer::new(Box::new(DeliveryMessage::System(wake)), None).unwrap(),
    ] {
        assert!(matches!(
            inbox.receive_offer(offer, clock.utc_now()).await.unwrap(),
            InboxOfferResult::Recorded { .. }
        ));
    }
}

fn schemas() -> Arc<codex_native_integration::NativePayloadSchemas> {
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
        for suffix in ["Params", "Response"] {
            definitions.insert(format!("{name}{suffix}"), json!({"type":"object"}));
        }
    }
    let bundle = codex_native_integration::NativeSchemaBundle::from_documents(
        std::collections::BTreeMap::from([(
            "codex_app_server_protocol.schemas.json".to_owned(),
            serde_json::to_vec(&json!({"definitions":{"v2":definitions}})).unwrap(),
        )]),
    )
    .unwrap();
    Arc::new(codex_native_integration::NativePayloadSchemas::from_bundle(&bundle).unwrap())
}

async fn serve(listener: Arc<tokio::net::UnixListener>, stop: CancellationToken) -> Vec<String> {
    let mut writes = Vec::new();
    loop {
        let stream = tokio::select! {
            ()=stop.cancelled()=>return writes,
            result=listener.accept()=> result.unwrap().0,
        };
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        while let Some(Ok(Message::Text(raw))) = socket.next().await {
            let frame: Value = serde_json::from_str(&raw).unwrap();
            let Some(id) = frame.get("id") else { continue };
            let method = frame["method"].as_str().unwrap();
            let result = match method {
                "initialize" => json!({}),
                "thread/read" | "thread/resume" => {
                    assert_eq!(frame["params"]["threadId"], THREAD);
                    json!({"thread":{"id":THREAD,"status":{"type":"idle"},"turns":[]}})
                }
                "turn/start" => {
                    assert_eq!(frame["params"]["threadId"], THREAD);
                    writes.push(frame["params"]["input"].to_string());
                    json!({"turn":{"id":"019f0000-0000-7000-8000-00000000ed14"}})
                }
                _ => panic!("unexpected native request {method}"),
            };
            socket
                .send(Message::Text(
                    json!({"id":id,"result":result}).to_string().into(),
                ))
                .await
                .unwrap();
            if method == "turn/start" {
                break;
            }
        }
    }
}

#[tokio::test]
async fn persisted_codex_direct_and_wake_cross_the_native_route_once_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("machine.sqlite");
    let machine: MachineId = MACHINE.parse().unwrap();
    let target = mail_target_for(MACHINE, THREAD);
    let clock = manual_clock();
    seed(&path, clock.clone(), &target).await;
    let mut history = InboxStore::new(MachineLocalStore::open(&path).await.unwrap());
    let direct = history.scan_direct_handoffs().await.unwrap().healthy;
    let wake = history.scan_wake_handoffs().await.unwrap().healthy;
    assert_eq!(direct.len(), 1);
    assert_eq!(wake.len(), 1);
    assert!(matches!(
        direct.first().unwrap().handoff,
        DirectHandoff::Waiting
    ));
    assert!(matches!(
        wake.first().unwrap().handoff,
        WakeHandoff::Waiting
    ));

    let mut host = Host::with_clock(false, clock.clone()).await;
    let now = || "2026-12-30T00:00:00Z".to_owned().try_into().unwrap();
    host.publication
        .unavailable(now(), "replacement".to_owned().try_into().unwrap())
        .unwrap();
    let schemas = schemas();
    host.publication
        .ready(
            now(),
            Some(schemas.schema_digest().to_owned().try_into().unwrap()),
            Some(schemas),
        )
        .unwrap();
    let _peer = host.restore(false, 1).await;
    let stop = CancellationToken::new();
    let server = tokio::spawn(serve(host.listener.clone(), stop.clone()));
    let endpoint = host.target.endpoint.clone();
    let credentials: NoticeCredentials = Arc::new(OnceLock::new());
    let store = CredentialsStore::open_in_directory_with_clock(root.path(), clock.as_ref())
        .await
        .unwrap();
    credentials
        .set(Arc::new(tokio::sync::Mutex::new(store)))
        .ok()
        .unwrap();
    let push = HostPushDelivery {
        rex: None,
        credentials,
        endpoints: Arc::new(FixedAdmittedEndpoints {
            admitted: target.clone(),
            harness: HarnessKind::Codex,
        }),
        fallback: None,
        provider_supervisor: Some(host.supervisor.clone()),
        provider_store: None,
        ownership: None,
        routes: HostTextRoutes {
            codex_route: Arc::new(CodexAppServerDeliveryRoute::new(
                endpoint.service_id.clone(),
                host.directory.clone(),
                NativeControlBackend {
                    endpoint: endpoint.clone(),
                    gate: host.publication.admission_gate(),
                    codex_home: root.path().to_owned(),
                },
                Arc::new(UnmaterializedThreadHolder::new()),
            )),
            codex_endpoint: endpoint,
            claude_peer_socket: Arc::new(ClaudeCodePeerSocket::new(root.path().join("peers"))),
        },
        claude_sessions: Arc::new(ClaudeCodeSessionRegistry::new(root.path().join("peers"))),
        machine_label: MachineLabel::try_from("Fixture Mac".to_owned()).unwrap(),
        proof_provider: Arc::new(ScriptedProof::None),
        directory: unrestricted_directory(),
        clock: clock.clone(),
        helper_turn_notifier: None,
    };
    let lane = Arc::new(IdleLinkLane {
        admitted: watch::channel(None).0,
        registered: watch::channel(None).0,
    });
    let mut sender = MachineLocalOutbox::new(MachineLocalStore::open(&path).await.unwrap());
    let now = clock.utc_now().timestamp_millis();
    let retried = claim(&mut sender, now).await;
    assert_eq!(
        retried.request.as_str(),
        "019f0000-0000-7000-8000-00000000ed15"
    );
    let mut inbox = RecipientInbox::new(
        InboxStore::new(MachineLocalStore::open(&path).await.unwrap()),
        machine.clone(),
        Arc::new(AllKnownDirectory),
        clock.clone(),
    );
    assert!(matches!(
        inbox
            .receive_offer(offer_for(&retried.payload), clock.utc_now())
            .await
            .unwrap(),
        InboxOfferResult::AlreadyDecided { .. }
    ));
    let accepted = OutboxWriteOutcome::from_accepted(
        &retried.payload,
        OutboxAccepted::SendMessage {
            message_id: DIRECT.parse().unwrap(),
        },
    )
    .unwrap();
    sender
        .record_outcome(&retried.request, &accepted, now)
        .await
        .unwrap();
    assert!(sender.earliest_waiting().await.unwrap().healthy.is_none());
    assert!(
        sender
            .sent_without_answer()
            .await
            .unwrap()
            .healthy
            .is_empty()
    );
    let outbox = OutboxWork::new(Box::new(sender), clock.clone());
    let mut custody = CustodyLink::new(lane, clock.clone(), Arc::new(ZeroJitter), outbox, inbox)
        .with_notice_port(push.notice_port(&machine))
        .with_wake_delivery_port(push.wake_port(&machine));
    let mut marks = custody.observe_handover_marks();
    let (_calls, group) = custody_task(custody, Arc::new(IgnoreCustodyEvents));
    let first = *marks.wait_for(Option::is_some).await.unwrap();
    clock.advance(Duration::from_secs(60)).unwrap();
    marks.wait_for(|mark| *mark != first).await.unwrap();
    let mut seen = false;
    for _ in 0..256 {
        let direct = history.scan_direct_handoffs().await.unwrap().healthy;
        let wake = history.scan_wake_handoffs().await.unwrap().healthy;
        if matches!(direct.first().unwrap().handoff, DirectHandoff::Seen { .. })
            && matches!(wake.first().unwrap().handoff, WakeHandoff::Seen { .. })
        {
            assert_eq!(direct.first().unwrap().message_id.as_str(), DIRECT);
            assert_eq!(wake.first().unwrap().message_id.as_str(), WAKE);
            seen = true;
            break;
        }
        tokio::task::yield_now().await;
    }
    if !seen {
        let direct = history.scan_direct_handoffs().await.unwrap().healthy;
        let wake = history.scan_wake_handoffs().await.unwrap().healthy;
        panic!(
            "handoffs after restart: {:?}, {:?}",
            direct.first().unwrap().handoff,
            wake.first().unwrap().handoff
        );
    }
    let before = *marks.borrow_and_update();
    clock.advance(Duration::from_secs(60)).unwrap();
    marks.wait_for(|mark| *mark != before).await.unwrap();
    group.request_stop();
    group.join().await.unwrap();
    stop.cancel();
    let writes = server.await.unwrap();
    assert_eq!(writes.len(), 2, "{writes:?}");
    assert_eq!(
        writes
            .iter()
            .filter(|line| line.contains("Wake after a restart"))
            .count(),
        1
    );
    assert_eq!(
        writes
            .iter()
            .filter(|line| line.contains("You have 1 new message. Read them with message_inbox."))
            .count(),
        1
    );
    host.supervisor.shutdown().await.unwrap();
}
