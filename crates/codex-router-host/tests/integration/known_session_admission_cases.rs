//! T-0295 real-assembly Host integration proof:
//! Through the shipping `CollaborationRuntime` (`CombinedRecipientSessionDirectory`,
//! `V0MessageAdmission`, `ApprovalOperations`, `MessageOperations`, `RecipientInbox`,
//! `WakeSessionProof`, HTTP `/mcp/coordination`, and Tokio Central):
//! - A managed Claude session (with a real UUID id so `CodexSessionInventory` queries
//!   the Codex gate) calls `approval_list`, `approval_read`, and `approval_decide`
//!   (a) with no Codex app-server and (b) with a live, readable Codex list and an
//!   unreadable live record in the Claude folder (so only the Claude record is at fault).
//! - A direct message to that Claude session arrives in both (a) and (b).
//! - A closed session is refused (`sessionClosed`) in both (a) and (b).
//! - An unknown UUID session id still returns `couldNotTell` in both (a) and (b).

mod admission_support;

use router_clock::ClockNow as _;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use admission_support::{
    DelegateHolder, FixtureKey, MacLinkObserver, MessageDeliveryTarget, call_coordination,
    call_coordination_status, captured_bearer, close_managed_claude, http_client,
    send_and_wait_for_answer, start_managed_claude, structured_content,
    wait_for_receipt_across_marks,
};
use approval_request_protocol::{HolderEnding, OfferedOptionId, PrivateEnding};
use central_link_client::WelcomeClockAnchor;
use codex_native_integration::NativeSchemaExport;
use codex_router_host::{
    BackendSchemaEvidence, CollaborationRuntime, CollaborationRuntimeInputs,
    ExternalProviderStartup, HostMessageSystemFixture, MessageSystemTestStart,
};
use codex_router_secret_store::data_key_custody::KeychainDataKeyCustody;
use collaboration_central_tokio::test_support::start_session_link_fixture;
use collaboration_protocol::{EndpointId, EndpointRef, ObservationTimestamp, ProviderKind};
use futures_util::{SinkExt as _, StreamExt as _};
use reqwest::Client;
use router_clock::{ManualClock, RuntimeClock as _};
use serde_json::{Value, json};
use switchboard_central_link::DialAddress;
use switchboard_coordination_ports::message_tools::AdmittedLocalSession;
use switchboard_message_system::{
    test_support::EnrolledFixtureMac, wake_tool_port::LocalSessionProofProvider as _,
};
use switchboard_ticket_authority::LocalOwnerProofAuthority;
use tokio::net::UnixListener;
use tokio::task::JoinHandle;
use tokio_tungstenite::tungstenite::Message;
use workspace_ids::{CentralSessionId, MachineId};

const UNKNOWN_UUID: &str = "019f0000-0000-7000-8000-00000000ffff";

struct ScenarioEnv<'a> {
    client: &'a Client,
    mcp_addr: SocketAddr,
    open_id: &'a str,
    closed_id: &'a str,
    open_bearer: &'a str,
    closed_bearer: &'a str,
    clock: &'a ManualClock,
    anchor: WelcomeClockAnchor,
    machine: &'a MachineId,
    link: &'a MacLinkObserver,
    holder: &'a mut DelegateHolder,
    child: &'a CentralSessionId,
}

async fn verify_all_tools_in_scenario(
    label: &str,
    env: &mut ScenarioEnv<'_>,
    ordinal: u16,
    decide_op: &str,
) -> Result<(), String> {
    let open_id = env.open_id;
    let closed_id = env.closed_id;
    let client = env.client;
    let mcp_addr = env.mcp_addr;
    let open_bearer = Some(env.open_bearer);
    let delivery = MessageDeliveryTarget {
        client,
        mcp_addr,
        bearer: open_bearer,
        clock: env.clock,
        anchor: env.anchor,
        machine: env.machine,
        link: env.link,
    };
    // 1. Known Claude session calls approval_list, approval_read, and approval_decide.
    let req_id = env.holder.raise(env.child, ordinal).await?;
    let list_reply = call_coordination(
        client,
        mcp_addr,
        open_bearer,
        "approval_list",
        json!({"callerSessionId": open_id}),
    )
    .await?;
    let list_sc = structured_content(&list_reply)?;
    if list_sc.get("kind").and_then(Value::as_str) != Some("returned")
        || !list_sc.to_string().contains(req_id.as_str())
    {
        return Err(format!("{label}: approval_list failed: {list_reply}"));
    }

    let read_reply = call_coordination(
        client,
        mcp_addr,
        open_bearer,
        "approval_read",
        json!({"callerSessionId": open_id, "requestId": req_id}),
    )
    .await?;
    let read_sc = structured_content(&read_reply)?;
    if read_sc.pointer("/value/kind").and_then(Value::as_str) != Some("request") {
        return Err(format!("{label}: approval_read failed: {read_reply}"));
    }

    let decide_fut = async {
        let decide_reply = call_coordination(
            client,
            mcp_addr,
            open_bearer,
            "approval_decide",
            json!({
                "callerSessionId": open_id,
                "operationId": decide_op,
                "requestId": req_id,
                "answer": {"kind": "approval", "optionId": 1},
            }),
        )
        .await?;
        let decide_sc = structured_content(&decide_reply)?;
        if decide_sc.pointer("/value/kind").and_then(Value::as_str) != Some("savedDecision") {
            return Err(format!("{label}: approval_decide failed: {decide_reply}"));
        }
        Ok(decide_reply)
    };
    let ending_fut = async {
        tokio::select! {
            ending = env.holder.take_ending() => ending,
            dropped = env.link.link_dropped() => Err(format!(
                "{label}: Mac link dropped while awaiting approval ending: {dropped}"
            )),
        }
    };
    let (_decide_reply, ending) = tokio::try_join!(decide_fut, ending_fut)?;
    let option_one = OfferedOptionId::new(1).map_err(|err| format!("{err:?}"))?;
    if ending.request_id() != &req_id
        || !matches!(
            ending.ending(),
            PrivateEnding::ProviderApproval {
                ending: HolderEnding::Decided { answer, .. }
            } if *answer == option_one
        )
    {
        return Err(format!("{label}: unexpected ending {ending:?}"));
    }

    // 2. Direct message to the known Claude session arrives and is readable in its inbox.
    let body = format!("direct message in {label}");
    let status = send_and_wait_for_answer(&delivery, open_id, open_id, &body).await?;
    let delivery_kind = status
        .pointer("/value/delivery/value/kind")
        .and_then(Value::as_str);
    if !matches!(delivery_kind, Some("delivered" | "seen")) {
        return Err(format!("{label}: expected delivered message, got {status}"));
    }
    let inbox_reply = call_coordination(
        client,
        mcp_addr,
        open_bearer,
        "message_inbox",
        json!({"callerSessionId": open_id}),
    )
    .await?;
    if !inbox_reply.to_string().contains(&body) {
        return Err(format!(
            "{label}: message body missing from inbox: {inbox_reply}"
        ));
    }

    // 3. Closed Claude session is refused on tools (revoked bearer) and incoming messages (`sessionClosed`).
    let (closed_status, closed_body) = call_coordination_status(
        client,
        mcp_addr,
        Some(env.closed_bearer),
        "approval_list",
        json!({"callerSessionId": closed_id}),
    )
    .await?;
    if closed_status == 200 && !closed_body.contains("sessionClosed") {
        return Err(format!(
            "{label}: closed session bearer must be refused: HTTP {closed_status} {closed_body}"
        ));
    }
    let closed_msg =
        send_and_wait_for_answer(&delivery, open_id, closed_id, "to closed session").await?;
    let closed_reason = closed_msg
        .pointer("/value/reason/value/kind")
        .and_then(Value::as_str);
    if closed_msg.pointer("/value/kind").and_then(Value::as_str) != Some("refused")
        || !matches!(
            closed_reason,
            Some("recipientSessionClosed" | "sessionClosed")
        )
    {
        return Err(format!(
            "{label}: expected closed refusal for message to closed session: {closed_msg}"
        ));
    }

    // 4. Unknown UUID session id still returns `couldNotTell` in both scenarios.
    for tool in ["message_inbox", "message_address"] {
        let unknown_reply = call_coordination(
            client,
            mcp_addr,
            None,
            tool,
            json!({"callerSessionId": UNKNOWN_UUID}),
        )
        .await?;
        let unknown_sc = structured_content(&unknown_reply)?;
        if unknown_sc.get("kind").and_then(Value::as_str) != Some("refused")
            || unknown_sc.pointer("/value/kind").and_then(Value::as_str) != Some("caller")
            || unknown_sc.pointer("/value/reason").and_then(Value::as_str) != Some("couldNotTell")
        {
            return Err(format!(
                "{label}: expected couldNotTell for unknown session on {tool}: {unknown_reply}"
            ));
        }
    }

    Ok(())
}

/// Starts a local mock Codex app-server answering `initialize` and `thread/loaded/list`
/// cleanly with an empty list, returning its schema export, background task handle, and
/// a counter of `thread/loaded/list` requests answered.
async fn start_readable_codex_list_fixture(
    root: &Path,
) -> Result<(Arc<NativeSchemaExport>, JoinHandle<()>, Arc<AtomicUsize>), String> {
    let mut definitions = serde_json::Map::new();
    for name in [
        "ThreadRead",
        "ThreadList",
        "ThreadResume",
        "ThreadStart",
        "ThreadLoadedList",
        "TurnStart",
        "TurnSteer",
        "TurnInterrupt",
    ] {
        definitions.insert(format!("{name}Params"), json!({"type": "object"}));
        definitions.insert(format!("{name}Response"), json!({"type": "object"}));
    }
    let schema = json!({"definitions": {"v2": definitions}});
    let generator = root.join("schema-generator");
    std::fs::write(
        &generator,
        format!(
            "#!/bin/sh\ncat > \"$5/codex_app_server_protocol.schemas.json\" <<'SCHEMA'\n{schema}\nSCHEMA\n"
        ),
    )
    .map_err(|err| format!("write schema generator: {err}"))?;
    std::fs::set_permissions(&generator, std::fs::Permissions::from_mode(0o700))
        .map_err(|err| format!("chmod schema generator: {err}"))?;
    let identity = codex_native_integration::executable_identity(&generator)
        .await
        .map_err(|err| format!("generator identity: {err}"))?;
    let export = NativeSchemaExport::generate(&identity, &root.join("native-schema"))
        .await
        .map_err(|err| format!("generate native schema: {err}"))?;
    let listener = UnixListener::bind(root.join("backend.sock"))
        .map_err(|err| format!("bind mock codex socket: {err}"))?;
    let list_requests = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&list_requests);
    let backend = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let counter = Arc::clone(&counter);
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
                    return;
                };
                while let Some(Ok(Message::Text(text))) = ws.next().await {
                    let Ok(request) = serde_json::from_str::<Value>(&text) else {
                        break;
                    };
                    let Some(id) = request.get("id") else {
                        continue;
                    };
                    let result = match request.get("method").and_then(Value::as_str) {
                        Some("initialize") => json!({}),
                        Some("thread/loaded/list") => {
                            counter.fetch_add(1, Ordering::AcqRel);
                            json!({"data": [], "nextCursor": null})
                        }
                        _ => json!({}),
                    };
                    if ws
                        .send(Message::Text(
                            json!({"id": id, "result": result}).to_string().into(),
                        ))
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            });
        }
    });
    Ok((Arc::new(export), backend, list_requests))
}

#[tokio::test]
async fn real_host_admits_known_claude_session_without_codex_and_with_unreadable_claude_peer() {
    let clock = Arc::new(ManualClock::new("2030-03-17T17:48:55Z".parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let parent = collaboration_central_tokio::test_support::socket_root().unwrap();
    let central_ref = &central;
    let enrolled = Arc::new(
        EnrolledFixtureMac::enroll(
            parent.path(),
            "m",
            clock.clone(),
            central.organization_id.as_str().parse().unwrap(),
            |machine| async move {
                let (enrollment, bearer) = central_ref
                    .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-000000002951")
                    .await
                    .unwrap();
                central_ref
                    .allow_session_workspace(machine.as_str())
                    .await
                    .unwrap();
                (
                    enrollment.parse().unwrap(),
                    switchboard_machine_enrollment::SecretValue::new(bearer).unwrap(),
                )
            },
        )
        .await,
    );
    let root = enrolled.root().to_owned();
    let machine = enrolled.address.machine_id.clone();
    let peers_dir = root.join("peers");
    std::fs::create_dir_all(&peers_dir).unwrap();
    let link = DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let enrolled_for_fixture = Arc::clone(&enrolled);
    let link_for_fixture = link.clone();
    let mac_observer_slot: Arc<std::sync::Mutex<Option<MacLinkObserver>>> =
        Arc::new(std::sync::Mutex::new(None));
    let mac_observer_slot_for_fixture = Arc::clone(&mac_observer_slot);
    let fixture = HostMessageSystemFixture::new(move |_, clock, recipients, events| {
        let enrolled = Arc::clone(&enrolled_for_fixture);
        let link = link_for_fixture.clone();
        let mac_observer_slot = Arc::clone(&mac_observer_slot_for_fixture);
        Box::pin(async move {
            let running = enrolled
                .start_with_events(link, clock, recipients, |_| events)
                .await;
            *mac_observer_slot.lock().unwrap() = Some(MacLinkObserver::capture(&running));
            running.system
        })
    });
    let capture_path = root.join("claude-bearers.jsonl");
    let mcp_bind = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|reservation| reservation.local_addr())
        .unwrap();
    let proofs = LocalOwnerProofAuthority::new(rustix::process::geteuid().as_raw()).unwrap();
    let claude_binding = crate::provider_fixture_launch::host_sdk(&capture_path, "known");
    let (native_export, native_backend, codex_list_requests) =
        start_readable_codex_list_fixture(&root).await.unwrap();
    let mut runtime = CollaborationRuntime::runtime_test_start_with_authenticated_message_system(
        CollaborationRuntimeInputs {
            mcp_stdio_bridge: None,
            directory: root.clone(),
            codex_home: root.join("codex-home"),
            backend_socket: root.join("backend.sock"),
            mcp_bind,
            native_schema: Some(Arc::clone(&native_export)),
            peer_registry_directory: Some(peers_dir.clone()),
            remote_control_server_name: None,
            owner_human_id: None,
        },
        vec![ExternalProviderStartup::Launch(Box::new(claude_binding))],
        MessageSystemTestStart {
            router_root: root.clone(),
            message_system: fixture,
            local_owner_proofs: proofs.verifier(),
            tailscale: None,
            session_key_custody: Some(KeychainDataKeyCustody::with_keychain(
                root.join("secrets"),
                Arc::new(FixtureKey),
            )),
        },
        clock.clone(),
    )
    .await
    .unwrap();

    let service_id = collaboration_runtime::load_service_identity(&root).unwrap();
    let endpoint = EndpointRef {
        service_id,
        endpoint_id: EndpointId::try_from(
            ProviderKind::ClaudeCode.canonical_endpoint_id().to_owned(),
        )
        .unwrap(),
    };
    let open_target = start_managed_claude(
        &runtime,
        endpoint.clone(),
        &root,
        "019f0000-0000-7000-8000-000000002952",
    )
    .await
    .unwrap();
    let open_id = String::from(open_target.session_id);
    assert_eq!(
        uuid::Uuid::parse_str(&open_id).unwrap().get_version_num(),
        7
    );
    let closed_target = start_managed_claude(
        &runtime,
        endpoint,
        &root,
        "019f0000-0000-7000-8000-000000002953",
    )
    .await
    .unwrap();
    let closed_id = String::from(closed_target.session_id.clone());
    assert_eq!(
        uuid::Uuid::parse_str(&closed_id).unwrap().get_version_num(),
        7
    );
    assert_ne!(open_id, closed_id);
    close_managed_claude(
        &runtime,
        &closed_target,
        "019f0000-0000-7000-8000-000000002954",
    )
    .await
    .unwrap();

    let admitted_open =
        AdmittedLocalSession::admitted_by_local_session_directory(workspace_ids::SessionRef {
            machine_id: machine.clone(),
            session_id: open_id.parse().unwrap(),
        });
    let proof = runtime
        .provider_supervisor_for_test()
        .unwrap()
        .session_proof_for_test()
        .proof_for(&admitted_open)
        .await
        .unwrap()
        .unwrap();
    let mut holder = DelegateHolder::open(&central).await.unwrap();
    let child = holder
        .delegate_of(&central, &proof.central_session_id)
        .await
        .unwrap();

    let client = http_client().unwrap();
    let anchor = WelcomeClockAnchor {
        central_time: clock.utc_now(),
        observed_at: clock.monotonic_now(),
    };
    let mac_link = mac_observer_slot
        .lock()
        .unwrap()
        .take()
        .expect("fixture Mac link observer captured at startup");
    let open_bearer = captured_bearer(&capture_path, &open_id).unwrap();
    let closed_bearer = captured_bearer(&capture_path, &closed_id).unwrap();
    let mut env = ScenarioEnv {
        client: &client,
        mcp_addr: mcp_bind,
        open_id: &open_id,
        closed_id: &closed_id,
        open_bearer: &open_bearer,
        closed_bearer: &closed_bearer,
        clock: &clock,
        anchor,
        machine: &machine,
        link: &mac_link,
        holder: &mut holder,
        child: &child,
    };

    // (a) No Codex app-server (unactivated NativeGenerationGate, empty Claude folder).
    verify_all_tools_in_scenario(
        "no-codex-app-server",
        &mut env,
        1,
        "019f0000-0000-7000-8000-000000002955",
    )
    .await
    .unwrap();
    assert_eq!(
        codex_list_requests.load(Ordering::Acquire),
        0,
        "case (a) must run with an unactivated Codex gate"
    );

    // (b) Live, readable Codex list + unreadable record of a live program in the Claude folder,
    // so only the Claude record is at fault.
    runtime
        .backend_ready(
            ObservationTimestamp::try_from("2030-03-17T17:48:55Z".to_owned()).unwrap(),
            Some(BackendSchemaEvidence {
                running_executable: native_export.executable(),
                export: &native_export,
            }),
        )
        .await
        .unwrap();
    let pid = std::process::id();
    std::fs::write(peers_dir.join(format!("{pid}.json")), "{unreadable").unwrap();
    verify_all_tools_in_scenario(
        "unreadable-live-claude-peer",
        &mut env,
        2,
        "019f0000-0000-7000-8000-000000002956",
    )
    .await
    .unwrap();
    assert!(
        codex_list_requests.load(Ordering::Acquire) > 0,
        "case (b) must query the live, readable Codex list so only the Claude record is at fault"
    );

    drop(holder);
    native_backend.abort();
    runtime.shutdown().await.unwrap();
    central.close().await.unwrap();
}

#[tokio::test]
async fn receipt_one_mark_late_arrives_on_the_following_mark() {
    use std::sync::atomic::AtomicBool;
    use switchboard_message_custody::flush_clock::{
        FlushJitter as _, MachineFlushJitter, wake_for_mark,
    };
    use switchboard_message_custody::flush_marks::next_mark_after;

    let clock = Arc::new(ManualClock::new("2030-03-17T17:48:55Z".parse().unwrap()));
    let anchor = WelcomeClockAnchor {
        central_time: clock.utc_now(),
        observed_at: clock.monotonic_now(),
    };
    let machine: MachineId = "019f0000-0000-7000-8000-00000000295a".parse().unwrap();
    let jitter = MachineFlushJitter::new(&machine);
    let flush_mark =
        runtime_primitives::SyncTime::from_unix_millis(clock.utc_now().timestamp_millis() + 5_000);
    let mark2 = next_mark_after(flush_mark);
    let mark3 = next_mark_after(mark2);
    let mark4 = next_mark_after(mark3);
    let wake2 = wake_for_mark(anchor, mark2, jitter.jitter_millis(mark2));
    let wake3 = wake_for_mark(anchor, mark3, jitter.jitter_millis(mark3));
    let wake4 = wake_for_mark(anchor, mark4, jitter.jitter_millis(mark4));
    let delivered = Arc::new(AtomicBool::new(false));
    let mac = tokio::spawn({
        let clock = Arc::clone(&clock);
        let delivered = Arc::clone(&delivered);
        async move {
            // Mark 2 fires before the inbox has saved the offer: no receipt yet.
            clock.sleep_until(wake2).await;
            // Mark 3 flushes the one-mark-late receipt before arming mark 4.
            clock.sleep_until(wake3).await;
            delivered.store(true, Ordering::Release);
            clock.sleep_until(wake4).await;
        }
    });
    let asks = Arc::new(AtomicUsize::new(0));
    let status = wait_for_receipt_across_marks(&clock, anchor, &machine, flush_mark, None, || {
        let delivered = Arc::clone(&delivered);
        let asks = Arc::clone(&asks);
        async move {
            asks.fetch_add(1, Ordering::AcqRel);
            let kind = if delivered.load(Ordering::Acquire) {
                "delivered"
            } else {
                "queued"
            };
            Ok(json!({"kind": "returned", "value": {"kind": "answered", "delivery": {"kind": "checked", "value": {"kind": kind}}}}))
        }
    })
    .await
    .unwrap();
    assert_eq!(
        status
            .pointer("/value/delivery/value/kind")
            .and_then(Value::as_str),
        Some("delivered")
    );
    assert_eq!(asks.load(Ordering::Acquire), 2);
    assert_eq!(clock.monotonic_now(), wake3);
    mac.abort();
}
