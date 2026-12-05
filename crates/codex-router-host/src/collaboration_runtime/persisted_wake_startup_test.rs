use std::{path::Path, sync::Arc, time::Duration};

use central_link_client::WelcomeClockAnchor;
use central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc;
use codex_router_secret_store::{
    data_key_custody::KeychainDataKeyCustody,
    session_secret_sealer::{SessionSecret, SessionSecretContext, SessionSecretSealer},
};
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use collaboration_client::CollaborationClient;
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationLoadRequest, ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, EndpointRef, OperationId, ProviderKind,
    ProviderRequestedPolicy, RouterAccess, SessionRef, parse_push_line,
};
use fleet_identity_protocol::{RegisterFleetSession, RegisterFleetSessionReply};
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::SyncTime;
use serde_json::{Value, json};
use switchboard_central_link::DialAddress;
use switchboard_coordination_ports::wake_tools::{
    FirstFireAnswer, WakeAnswer, WakeDeliveryListArguments, WakeSendArguments, WakeToolResult,
    WakeWaitFirstFireArguments,
};
use switchboard_machine_core_store::{
    HandoffReceiptState, InboxStore, MACHINE_LOCAL_DATABASE, MachineLocalStore, WakeHandoff,
    WakeHandoffRow,
};
use switchboard_message_custody::flush_marks::next_mark_after;
use switchboard_message_system::{
    CentralWorkOutcome, CentralWorkPort,
    test_support::EnrolledFixtureMac,
    wake_tool_port::{CentralSessionId, LocalSessionProofProvider},
};
use switchboard_session_store::{
    ProviderOperationStore, ProviderRegistrationAttachment, ProviderRegistrationCreator,
    ProviderRegistrationLaunch, ProviderRegistrationState, ProviderSessionBinding,
    ProviderSessionRecord, StoredHarness, StoredSessionKind,
};
use workspace_ids::WakeId;
use workspace_model::s4a_wake_wire::WakeDeliveryState;

use super::super::{CollaborationRuntime, message_startup::HostMessageSystemFixture};
use super::{HostMessageStartup, start_host_with_providers};
use crate::{
    ExternalProviderLaunchBinding, ExternalProviderStartup, provider_test_support::AcpFixtureScript,
};

#[path = "persisted_wake_clock_test_support.rs"]
mod wake_clock;
use wake_clock::{MarkClock, advance_to_flush_mark, fire_after_mac_due_pass};

#[path = "wake_proof_keychain_test_support.rs"]
mod wake_keychain;
use wake_keychain::{KeyMode, SessionKeychain};

pub(super) fn test_session_key_custody(secrets_root: std::path::PathBuf) -> KeychainDataKeyCustody {
    KeychainDataKeyCustody::with_keychain(secrets_root, Arc::new(SessionKeychain::default()))
}
#[path = "persisted_wake_proof_guard_test.rs"]
mod proof_guard;
#[path = "persisted_session_request_test_support.rs"]
mod session_request;

const SESSION: &str = "persisted-wake-session";
const WAKE_TEXT: &str = "Check the signed Wake proof";
const DUE: &str = "2030-03-17T17:50:00Z";

#[tokio::test]
async fn shipping_host_wake_from_persisted_session_reaches_seen() {
    Box::pin(shipping_host_wake(false)).await;
}

#[tokio::test]
async fn shipping_host_retries_guarded_wake_during_keychain_unavailability() {
    Box::pin(shipping_host_wake(true)).await;
}

async fn shipping_host_wake(defer_first_handoff: bool) {
    let clock = Arc::new(ManualClock::new("2030-03-17T17:48:55Z".parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let parent = tempfile::tempdir_in("/tmp").unwrap();
    let enrolled = Arc::new(enroll_wake_mac(&central, parent.path(), clock.clone()).await);
    let root = enrolled.root().to_owned();
    let machine = enrolled.address.machine_id.clone();
    let target = SessionRef {
        endpoint: EndpointRef {
            service_id: collaboration_runtime::load_service_identity(&root).unwrap(),
            endpoint_id: ProviderKind::ClaudeCode
                .canonical_endpoint_id()
                .to_owned()
                .try_into()
                .unwrap(),
        },
        session_id: SESSION.to_owned().try_into().unwrap(),
    };
    let session = provider_session(&root, target.clone(), &clock);
    let load_wire = root.join("wake-load.json");
    let wire = root.join("wake-prompt.json");
    let startup_provider = scripted_provider(&root, &load_wire, &wire);
    let link = DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let keychain = Arc::new(SessionKeychain::default());
    let custody = KeychainDataKeyCustody::with_keychain(root.join("secrets"), keychain.clone());
    let (issued, binding) = tokio::sync::oneshot::channel();
    let issued = Arc::new(std::sync::Mutex::new(Some(issued)));
    let (wall_marks, mut mac_marks) = tokio::sync::watch::channel(None);
    let fixture_custody = custody.clone();
    let fixture_session = session.clone();
    let link_fixture = HostMessageSystemFixture::new(move |_, clock, recipients, events| {
        let enrolled = enrolled.clone();
        let link = link.clone();
        let custody = fixture_custody.clone();
        let session = fixture_session.clone();
        let issued = issued.clone();
        let clock = Arc::new(MarkClock {
            clock,
            wall_marks: wall_marks.clone(),
        });
        Box::pin(async move {
            let running = enrolled
                .start_with_events(link, clock.clone(), recipients, |_| events)
                .await;
            let central_id = register_and_persist(
                enrolled.root(),
                running.system.central_calls(),
                clock.as_ref(),
                &custody,
                &session,
            )
            .await;
            assert!(
                issued
                    .lock()
                    .unwrap()
                    .take()
                    .unwrap()
                    .send(central_id)
                    .is_ok()
            );
            running.system
        })
    });
    let startup = HostMessageStartup::new(root.clone(), root.join("secrets"))
        .with_fixture(Some(link_fixture))
        .with_session_key_custody_fixture(custody);
    let runtime =
        start_host_with_providers(&root, Some(startup), clock.clone(), vec![startup_provider])
            .await;
    let central_id = binding.await.unwrap();
    let anchor = WelcomeClockAnchor {
        central_time: clock.utc_now(),
        observed_at: clock.monotonic_now(),
    };
    load_registered_provider(&runtime, &session).await;
    let bearer_token = extract_load_bearer_token(&load_wire);

    let client = CollaborationClient::connect_fixture(&root, SESSION, clock.clone())
        .await
        .unwrap()
        .with_fixture_bearer_token(bearer_token);
    session_request::assert_persisted_request_admitted(&client, &central, &central_id).await;
    let input: WakeSendArguments = serde_json::from_value(json!({
        "callerSessionId": SESSION,
        "target": {"machineId": machine, "sessionId": SESSION},
        "timing": {"kind": "at", "at": DUE},
        "expiry": {"kind": "none"},
        "text": WAKE_TEXT,
        "deliveryMode": "auto",
        "generationGuard": central_id,
        "onExisting": "refuse",
    }))
    .unwrap();
    let sent = client
        .wake_send(input)
        .await
        .expect("served wake_send reply");
    let WakeToolResult::Returned(WakeAnswer::Created {
        wake_id,
        next_due_at,
        ..
    }) = sent
    else {
        panic!("persisted registered session was refused by shipping wake_send: {sent:?}");
    };
    assert_eq!(
        next_due_at,
        DUE.parse::<workspace_model::Timestamp>().unwrap()
    );
    eprintln!("serving Wake authenticated the reopened session and created a Wake");
    let mut inbox = InboxStore::new(
        MachineLocalStore::open(&root.join(MACHINE_LOCAL_DATABASE))
            .await
            .unwrap(),
    );
    let due = SyncTime::from_unix_millis(next_due_at.timestamp_millis());
    fire_after_mac_due_pass(&central, &mut mac_marks, due).await;
    wait_for_handoff(&mut inbox, &wake_id, |_| true).await;
    eprintln!("Central fired and the Mac persisted the offered Wake");
    let fired = client
        .wake_wait_first_fire(WakeWaitFirstFireArguments {
            caller_session_id: Some(SESSION.parse().unwrap()),
            wake_id: wake_id.clone(),
            timeout_seconds: 35.try_into().unwrap(),
            cursor: None,
        })
        .await
        .unwrap();
    let WakeToolResult::Returned(FirstFireAnswer::Fired {
        occurrence_id,
        due_at,
        ..
    }) = fired
    else {
        panic!("Central did not report first fire: {fired:?}");
    };
    assert_eq!(due_at, next_due_at);

    let mut handoff_mark = next_mark_after(due);
    if defer_first_handoff {
        keychain.set(KeyMode::Unavailable);
        let (entered, release) = keychain.hold_next_read();
        advance_to_flush_mark(&clock, anchor, &machine, handoff_mark);
        entered.await.unwrap();
        wait_for_handoff(&mut inbox, &wake_id, |row| {
            matches!(row.handoff, WakeHandoff::Writing { .. })
        })
        .await;
        release.send(()).unwrap();
        wait_for_handoff(&mut inbox, &wake_id, |row| {
            row.handoff == WakeHandoff::Waiting
        })
        .await;
        assert!(!wire.exists(), "deferred Wake reached the provider");
        eprintln!("guarded Wake returned to Waiting during temporary Keychain unavailability");
        keychain.set(KeyMode::Available);
        handoff_mark = next_mark_after(handoff_mark);
        drop(
            mac_marks
                .wait_for(|mark| *mark == Some(handoff_mark))
                .await
                .unwrap(),
        );
    }
    advance_to_flush_mark(&clock, anchor, &machine, handoff_mark);
    let handed_off = wait_for_handoff(&mut inbox, &wake_id, |row| {
        matches!(row.handoff, WakeHandoff::Seen { .. })
    })
    .await;
    assert_eq!(handed_off.generation_guard, Some(central_id));
    assert_eq!(handed_off.target.machine_id, machine);
    assert_eq!(handed_off.target.session_id.as_str(), SESSION);
    assert_eq!(handed_off.text.as_str(), WAKE_TEXT);
    assert_provider_prompt(&wire, &handed_off).await;
    eprintln!("the scripted ACP peer accepted the exact Wake prompt");

    wait_for_handoff(&mut inbox, &wake_id, |row| row.delivery_receipt_confirmed).await;
    eprintln!("Central acknowledged the Mac's Delivered receipt");
    let seen_mark = next_mark_after(handoff_mark);
    drop(
        mac_marks
            .wait_for(|mark| *mark == Some(seen_mark))
            .await
            .unwrap(),
    );
    advance_to_flush_mark(&clock, anchor, &machine, seen_mark);
    let settled = wait_for_handoff(&mut inbox, &wake_id, |row| {
        matches!(
            row.handoff,
            WakeHandoff::Seen {
                receipt: HandoffReceiptState::Recorded,
                ..
            }
        )
    })
    .await;
    assert!(settled.delivery_receipt_confirmed);
    let answer = client
        .wake_delivery_list(WakeDeliveryListArguments {
            caller_session_id: Some(SESSION.parse().unwrap()),
            wake_id,
            limit: Default::default(),
            after_delivery_id: None,
        })
        .await
        .unwrap();
    let WakeToolResult::Returned(WakeAnswer::DeliveriesListed { deliveries, .. }) = answer else {
        panic!("Central did not return the delivery: {answer:?}");
    };
    let [delivery] = deliveries.as_slice() else {
        panic!("expected one Central delivery");
    };
    assert_eq!(delivery.state, WakeDeliveryState::Accepted);
    assert_eq!(delivery.occurrence_id, occurrence_id);
    let wrong_machine = workspace_ids::AdmittedLocalSession::admitted_by_local_session_directory(
        workspace_ids::SessionRef {
            machine_id: "019f0000-0000-7000-8000-00000000cd34".parse().unwrap(),
            session_id: SESSION.parse().unwrap(),
        },
    );
    let proof = runtime
        .external_provider_supervisor
        .as_ref()
        .unwrap()
        .wake_session_proof();
    assert!(proof.proof_for(&wrong_machine).await.unwrap().is_none());
    assert_eq!(keychain.additions(), 0);
    eprintln!("the Mac recorded Seen and Central settled the first-fire occurrence as Accepted");
    drop(client);
    runtime.shutdown().await.unwrap();
    central.close().await.unwrap();
}

async fn enroll_wake_mac(
    central: &MachineLinkFixture,
    parent: &Path,
    clock: Arc<ManualClock>,
) -> EnrolledFixtureMac {
    EnrolledFixtureMac::enroll(
        parent,
        "wake-mac",
        clock,
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, bearer) = central
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000cd21")
                .await
                .unwrap();
            central
                .allow_session_workspace(machine.as_str())
                .await
                .unwrap();
            (
                enrollment.parse().unwrap(),
                switchboard_machine_enrollment::SecretValue::new(bearer).unwrap(),
            )
        },
    )
    .await
}

fn provider_session(root: &Path, target: SessionRef, clock: &ManualClock) -> ProviderSessionRecord {
    ProviderSessionRecord {
        working_directory: root.display().to_string().try_into().unwrap(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: target.clone().into(),
        approver: target.clone().into(),
        target,
        updated_at_ms: clock.utc_now().timestamp_millis(),
        resume: Default::default(),
    }
}

async fn register_and_persist(
    root: &Path,
    calls: CentralWorkPort,
    clock: &dyn RuntimeClock,
    custody: &KeychainDataKeyCustody,
    session: &ProviderSessionRecord,
) -> CentralSessionId {
    let link = calls.registered_link().unwrap();
    let enrollment = link.enrollment();
    let workspace = collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
    let request: RegisterFleetSession = serde_json::from_value(json!({
        "agentSessionId": SESSION, "workspaceId": workspace, "agentProgram": "claude",
        "sessionKind": {"kind": "ordinary"}, "creator": {"kind": "routerOperator"},
        "mode": {"kind": "initial"},
    }))
    .unwrap();
    let reply = calls
        .call_on::<RegisterFleetSessionRpc>(
            &link,
            enrollment.organization_id.clone(),
            request,
            clock.monotonic_now().after(Duration::from_secs(10)),
        )
        .await;
    let CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
        address,
        central_session_id,
        secret,
    }) = reply
    else {
        panic!("real Central must issue a session binding");
    };
    assert_eq!(address.machine_id, enrollment.machine_id);
    assert_eq!(address.session_id.as_str(), SESSION);
    let attachment = ProviderRegistrationAttachment {
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
        organization_id: enrollment.organization_id.as_str().parse().unwrap(),
        workspace_id: workspace.parse().unwrap(),
    };
    let sealer = SessionSecretSealer::load(custody).await.unwrap();
    let context = SessionSecretContext::new(
        attachment.machine_id.as_str(),
        attachment.enrollment_id.as_str(),
        SESSION,
        central_session_id.as_str(),
    )
    .unwrap();
    let sealed = sealer
        .seal(
            &context,
            &SessionSecret::copy_from(secret.expose_secret()).unwrap(),
        )
        .unwrap();
    let binding = ProviderSessionBinding::new(central_session_id.clone());
    let mut credentials = switchboard_credentials_store::CredentialsStore::open_in_directory(root)
        .await
        .unwrap();
    let credential_write = switchboard_credentials_store::SessionCredentialWrite::new(
        central_session_id.clone(),
        attachment.machine_id.clone(),
        attachment.organization_id.as_str().to_owned(),
        attachment.enrollment_id.as_str().to_owned(),
        attachment.workspace_id.clone(),
        switchboard_credentials_store::StoredCredentialHarness::Claude,
        String::from(session.target.endpoint.service_id.clone()),
        String::from(session.target.endpoint.endpoint_id.clone()),
        String::from(session.target.session_id.clone())
            .try_into()
            .unwrap(),
        sealed,
    )
    .unwrap();
    credentials
        .save_session_credential(&credential_write, session.updated_at_ms)
        .await
        .unwrap();
    credentials.close().await.unwrap();
    let path = root.join("provider-operations.sqlite");
    let mut store = ProviderOperationStore::open(&path).await.unwrap();
    store
        .record_provider_launch(session, &attachment, &launch_facts())
        .await
        .unwrap();
    store
        .save_provider_registration(
            &session.target,
            &attachment,
            &binding,
            session.updated_at_ms,
        )
        .await
        .unwrap();
    store.close().await.unwrap();

    let mut reopened = ProviderOperationStore::open(&path).await.unwrap();
    assert_eq!(
        reopened
            .provider_registration_state(&session.target)
            .await
            .unwrap(),
        Some(ProviderRegistrationState::Registered {
            attachment,
            binding
        })
    );
    reopened.close().await.unwrap();
    central_session_id
}

fn launch_facts() -> ProviderRegistrationLaunch {
    ProviderRegistrationLaunch {
        agent_program: StoredHarness::Claude,
        session_kind: StoredSessionKind::Ordinary {},
        creator: ProviderRegistrationCreator::RouterOperator,
    }
}

fn scripted_provider(root: &Path, load_wire: &Path, wire: &Path) -> ExternalProviderStartup {
    let launch = AcpFixtureScript::new()
        .expect_request("initialize", "initialize", json!({"protocolVersion": 1}))
        .respond(
            "initialize",
            json!({
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": true, "mcpCapabilities": {"http": true}},
            }),
        )
        .expect_recorded_request(
            "load",
            "session/load",
            json!({"sessionId": SESSION}),
            load_wire,
        )
        .respond("load", json!({}))
        .expect_recorded_request(
            "wake",
            "session/prompt",
            json!({"sessionId": SESSION}),
            wire,
        )
        .respond("wake", json!({"stopReason": "end_turn"}))
        .launch();
    let mut binding =
        ExternalProviderLaunchBinding::claude(launch.executable.clone(), launch.arguments.clone())
            .unwrap();
    binding.launch = launch;
    codex_router_test_support::global_claude_fixture::declare_global_claude_fixture(
        root,
        &mut binding.launch.environment,
    )
    .unwrap();
    ExternalProviderStartup::Launch(binding)
}

async fn load_registered_provider(runtime: &CollaborationRuntime, session: &ProviderSessionRecord) {
    let store = runtime.provider_store.as_ref().unwrap();
    loop {
        if store
            .lock()
            .await
            .session_record(&session.target)
            .await
            .unwrap()
            .is_some()
        {
            break;
        }
        tokio::task::yield_now().await;
    }
    let supervisor = runtime
        .external_provider_supervisor
        .as_ref()
        .expect("shipping provider supervisor");
    let operation_id = OperationId::generate();
    supervisor
        .load(ConversationLoadRequest {
            operation_id: operation_id.clone(),
            target: session.target.clone(),
            generation: None,
            working_directory: session.working_directory.clone(),
            requested_by: session.created_by.clone(),
            approver: session.approver.clone(),
            requested_policy: session.requested_policy.clone(),
        })
        .await
        .unwrap();
    let loaded = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: 10.try_into().unwrap(),
        })
        .await
        .unwrap();
    assert!(
        matches!(
            loaded.output,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::Loaded { .. },
            }
        ),
        "{:?}",
        loaded.output
    );
}

async fn wait_for_handoff(
    inbox: &mut InboxStore,
    wake_id: &WakeId,
    ready: impl Fn(&WakeHandoffRow) -> bool,
) -> WakeHandoffRow {
    loop {
        let scanned = inbox.scan_wake_handoffs().await.unwrap();
        assert!(scanned.corrupt_rows.is_empty());
        for row in scanned
            .healthy
            .into_iter()
            .filter(|row| &row.wake_id == wake_id)
        {
            assert!(
                !matches!(
                    row.handoff,
                    WakeHandoff::NotKnown | WakeHandoff::Refused { .. }
                ),
                "{:?}",
                row.handoff
            );
            if ready(&row) {
                return row;
            }
        }
        tokio::task::yield_now().await;
    }
}

async fn assert_provider_prompt(wire: &Path, row: &WakeHandoffRow) {
    let request: Value = loop {
        match tokio::fs::read(wire).await {
            Ok(bytes) => match serde_json::from_slice(&bytes) {
                Ok(request) => break request,
                Err(error) if error.is_eof() => tokio::task::yield_now().await,
                Err(error) => panic!("could not decode ACP prompt receipt: {error}"),
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                tokio::task::yield_now().await;
            }
            Err(error) => panic!("could not read ACP prompt receipt: {error}"),
        }
    };
    assert_eq!(request["method"], "session/prompt");
    assert_eq!(request["params"]["sessionId"], SESSION);
    let prompt = request["params"]["prompt"][0]["text"].as_str().unwrap();
    assert!(prompt.contains(WAKE_TEXT));
    let notice = parse_push_line(prompt).expect("provider received the rendered Wake notice");
    assert_eq!(notice.kind, collaboration_protocol::PushKind::Wake);
    assert_eq!(notice.link.push_id().as_str(), row.message_id.as_str());
}

fn extract_load_bearer_token(load_wire: &Path) -> String {
    let request: Value = serde_json::from_slice(
        &std::fs::read(load_wire).expect("recorded ACP session/load request"),
    )
    .expect("valid ACP session/load JSON");
    request["params"]["mcpServers"]
        .as_array()
        .expect("mcpServers array")
        .iter()
        .filter_map(|server| server["headers"].as_array())
        .flatten()
        .find_map(|header| {
            let name = header["name"].as_str()?;
            let value = header["value"].as_str()?;
            name.eq_ignore_ascii_case("authorization")
                .then(|| value.strip_prefix("Bearer ").map(str::to_owned))
                .flatten()
        })
        .expect("Hop 1 Bearer token delivered on ACP session/load")
}
