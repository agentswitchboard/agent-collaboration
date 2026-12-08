#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Exercises the real shipping `CollaborationRuntime` production composition for
//! prompt-cache keep-warm: `startup_composition` -> `compose_provider_cache_warms`
//! -> `message_startup` -> `/mcp/coordination` (`keep_warm_set` / `keep_warm_effective`)
//! -> real Tokio Central -> `CentralKeepWarmPolicyResolver` -> `ProviderCacheWarm`
//! -> `SupervisorWarmPromptSubmitter` -> real Cursor ACP fixture on one `ManualClock`.

use std::{path::Path, sync::Arc, time::Duration};

use central_link_protocol::session_lifecycle_rpc::RegisterFleetSessionRpc;
use codex_router_secret_store::{
    data_key_custody::KeychainDataKeyCustody,
    session_secret_sealer::{SessionSecret, SessionSecretContext, SessionSecretSealer},
};
use collaboration_central_conformance::session_link_scenarios::SESSION_WORKSPACE;
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use collaboration_client::CollaborationClient;
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationLoadRequest, ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, EndpointRef, OperationId, ProviderKind,
    ProviderRequestedPolicy, RouterAccess, SessionRef,
};
use collaboration_runtime::provider_cache_warm::{WarmModelFence, confirmed_session_model};
use fleet_identity_protocol::{RegisterFleetSession, RegisterFleetSessionReply};
use provider_session_machines::session_setting_machine::SettingValueId;
use router_clock::{ManualClock, RuntimeClock};
use serde_json::{Value, json};
use session_event_model::{InputId, PromptContent, ProviderSubmission, ProviderTurnInput};
use switchboard_central_link::DialAddress;
use switchboard_coordination_ports::keep_warm_tools::{
    CentralSessionId, EffectiveKeepWarmView, HarnessKind, KeepWarmEffectiveArguments,
    KeepWarmEffectiveOutput, KeepWarmPolicyInput, KeepWarmPolicyWire, KeepWarmScopeInput,
    KeepWarmSetArguments, KeepWarmSetOutput, KeepWarmSourceWire, KeepWarmToolRefusal,
    KeepWarmToolResult, MessageCallerRefusal,
};
use switchboard_message_system::{
    CentralWorkOutcome, CentralWorkPort, test_support::EnrolledFixtureMac,
};
use switchboard_session_store::{
    ProviderOperationStore, ProviderRegistrationAttachment, ProviderRegistrationCreator,
    ProviderRegistrationLaunch, ProviderSessionBinding, ProviderSessionRecord, StoredHarness,
    StoredSessionKind,
};

use super::super::{CollaborationRuntime, message_startup::HostMessageSystemFixture};
use super::persisted_wake_startup::test_session_key_custody;
use super::{HostMessageStartup, start_host_with_providers};
use crate::{
    ExternalProviderLaunchBinding, ExternalProviderStartup, ProviderPromptContentsRequest,
    external_provider_supervisor::PromptBusyPolicy, provider_cache_warm::WARM_PROMPT_TEXT,
};

const CURSOR_SESSION: &str = "shipping-cursor-keep-warm";

#[tokio::test]
async fn shipping_host_wires_cursor_keep_warm_through_production_composition() {
    let clock = Arc::new(ManualClock::new("2030-03-17T18:00:00Z".parse().unwrap()));
    let central = start_session_link_fixture(clock.clone()).await.unwrap();
    let parent = tempfile::tempdir_in("/tmp").unwrap();
    let enrolled = Arc::new(enroll_mac(&central, parent.path(), clock.clone()).await);
    let root = enrolled.root().to_owned();
    let target = SessionRef {
        endpoint: EndpointRef {
            service_id: collaboration_runtime::load_service_identity(&root).unwrap(),
            endpoint_id: ProviderKind::Cursor
                .canonical_endpoint_id()
                .to_owned()
                .try_into()
                .unwrap(),
        },
        session_id: CURSOR_SESSION.to_owned().try_into().unwrap(),
    };
    let session = ProviderSessionRecord {
        working_directory: root.display().to_string().try_into().unwrap(),
        requested_policy: ProviderRequestedPolicy {
            access: RouterAccess::WriteRestricted,
        },
        created_by: target.clone().into(),
        approver: target.clone().into(),
        target: target.clone(),
        updated_at_ms: clock.utc_now().timestamp_millis(),
        resume: Default::default(),
    };
    let warm_wire = root.join("cursor-warm-prompt.json");
    let startup_provider = scripted_cursor_provider(&warm_wire);
    let link = DialAddress::test_loopback(
        &central
            .url(central.organization_id.as_str())
            .replacen("http://", "ws://", 1),
    )
    .unwrap();
    let custody = test_session_key_custody(root.join("secrets"));
    let (issued, binding) = tokio::sync::oneshot::channel();
    let issued = Arc::new(std::sync::Mutex::new(Some(issued)));
    let fixture_custody = custody.clone();
    let fixture_session = session.clone();
    let link_fixture = HostMessageSystemFixture::new(move |_, clock, recipients, events| {
        let enrolled = enrolled.clone();
        let link = link.clone();
        let custody = fixture_custody.clone();
        let session = fixture_session.clone();
        let issued = issued.clone();
        Box::pin(async move {
            let running = enrolled
                .start_with_events(link, clock.clone(), recipients, |_| events)
                .await;
            let central_id = register_and_persist_cursor(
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
    assert_cursor_binding_started(&runtime, &session, &root, clock.clone()).await;
    load_cursor_provider(&runtime, &session).await;

    let client = CollaborationClient::connect_fixture(&root, CURSOR_SESSION, clock.clone())
        .await
        .unwrap();

    // 1. Impersonating the registered CURSOR_SESSION over the LoopbackTcp / Tailnet listener
    //    is refused before admission or Central dispatch (`ownerSocketRequired`)!
    let tcp_url = format!("http://{}/mcp/coordination", runtime.mcp_listen_address());
    let tcp_body: Value = reqwest::Client::new()
        .post(&tcp_url)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(
            reqwest::header::ACCEPT,
            "application/json, text/event-stream",
        )
        .header("mcp-protocol-version", "2025-06-18")
        .json(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "keep_warm_set",
                "arguments": {
                    "callerSessionId": CURSOR_SESSION,
                    "scope": {"kind": "org"},
                    "harness": "cursor",
                    "policy": {"kind": "enabled", "everyMinutes": 4, "forHours": 2}
                }
            }
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        tcp_body.pointer("/result/structuredContent"),
        Some(&json!({"kind": "refused", "value": {"kind": "ownerSocketRequired"}})),
        "LoopbackTcp listener must refuse keep_warm_set even with a valid registered callerSessionId: {tcp_body}"
    );

    // 1b. Unknown caller on the owner-only Unix socket is also refused before Central.
    let unknown = client
        .keep_warm_set(KeepWarmSetArguments {
            model: None,
            caller_session_id: "unknown-caller".parse().unwrap(),
            scope: KeepWarmScopeInput::Session {
                id: central_id.clone(),
            },
            harness: HarnessKind::Cursor,
            policy: KeepWarmPolicyInput::Enabled {
                every_minutes: 4,
                for_hours: 2,
            },
        })
        .await
        .unwrap();
    assert_eq!(
        unknown,
        KeepWarmToolResult::Refused(KeepWarmToolRefusal::Caller {
            reason: MessageCallerRefusal::UnknownSession,
        })
    );

    // 2. Registered Cursor session starts Disabled by compiled default (TCP call wrote nothing).
    let default_eff = client
        .keep_warm_effective(KeepWarmEffectiveArguments {
            caller_session_id: CURSOR_SESSION.parse().unwrap(),
            session_id: central_id.clone(),
            model: None,
        })
        .await
        .unwrap();
    assert!(matches!(
        default_eff,
        KeepWarmToolResult::Returned(KeepWarmEffectiveOutput {
            effective: EffectiveKeepWarmView {
                subject: _,
                policy: KeepWarmPolicyWire::Disabled {},
                source: KeepWarmSourceWire::CompiledDefault {},
                session_toggle_enabled: true,
            },
        })
    ));

    // 2b. Cancelling the warm submission fence AFTER supervisor task retention and BEFORE
    //     provider-owner admission aborts delivery with zero prompt reaching the Cursor ACP process!
    let supervisor = runtime.external_provider_supervisor.as_ref().unwrap();
    {
        let owner = supervisor
            .session_owner_for(&session.target)
            .expect("loaded cursor owner");
        let snap = owner.snapshots().borrow().clone();
        let provider_session_machines::session_lifecycle_machine::SessionLifecycle::Live {
            generation,
        } = snap.lifecycle
        else {
            panic!("expected live cursor session");
        };
        let fenced_op = OperationId::generate();
        let (entered, release) = supervisor.pause_before_owner_prompt(fenced_op.clone());
        let fence = tokio_util::sync::CancellationToken::new();
        let fence_for_submit = fence.clone();
        let sup_clone = Arc::clone(supervisor);
        let req = ProviderPromptContentsRequest {
            operation_id: fenced_op,
            input_id: InputId::generate(),
            target: session.target.clone(),
            requested_by: session.created_by.clone(),
            approver: session.approver.clone(),
            input: ProviderTurnInput::Prompt(ProviderSubmission::plain(vec![
                PromptContent::text(WARM_PROMPT_TEXT.to_owned()).unwrap(),
            ])),
            busy: PromptBusyPolicy::RefuseBusy,
        };
        let run = crate::provider_cache_warm::WarmRun {
            owner: snap.owner,
            generation,
        };
        let task = tokio::spawn(async move {
            sup_clone
                .submit_warm_owner_prompt(req, run, fence_for_submit, WarmModelFence::AnyModel)
                .await
        });
        entered.await.unwrap();
        fence.cancel();
        let _ = release.send(());
        assert!(
            task.await.unwrap().is_err(),
            "post-retention fence cancellation must refuse before owner admission"
        );
        if let Ok(bytes) = tokio::fs::read(&warm_wire).await
            && let Ok(frames) = serde_json::from_slice::<Vec<Value>>(&bytes)
        {
            let leaked = frames.iter().any(|frame| {
                frame
                    .pointer("/params/prompt")
                    .and_then(Value::as_array)
                    .is_some_and(|parts| {
                        parts.iter().any(|part| {
                            part.get("text").and_then(Value::as_str) == Some(WARM_PROMPT_TEXT)
                        })
                    })
            });
            assert!(!leaked, "fenced warm prompt must never reach Cursor ACP");
        }
    }

    // 2c. A warm prompt Central authorized for another model is refused at the owner's own
    //     admission: the owner confirms the fixture's model, read straight from its snapshot,
    //     before any observer or ledger has to have seen it.
    refuses_a_warm_prompt_authorized_for_another_model(supervisor, &session, &warm_wire).await;

    // 3. Enable Cursor keep-warm at 4m/2h through production owner-only control socket -> Central.
    let set = client
        .keep_warm_set(KeepWarmSetArguments {
            model: None,
            caller_session_id: CURSOR_SESSION.parse().unwrap(),
            scope: KeepWarmScopeInput::Session { id: central_id },
            harness: HarnessKind::Cursor,
            policy: KeepWarmPolicyInput::Enabled {
                every_minutes: 4,
                for_hours: 2,
            },
        })
        .await
        .unwrap();
    assert!(matches!(
        set,
        KeepWarmToolResult::Returned(KeepWarmSetOutput { .. })
    ));

    // 4. Complete a real prompt turn on the production Cursor endpoint, wait for the 4m
    //    warm timer to arm on the Host's ManualClock, advance 4m, and prove the real Cursor
    //    ACP process receives `"Cache warm: reply ok"`!
    let real_op = OperationId::generate();
    let content = PromptContent::text("real cursor work".to_owned()).unwrap();
    supervisor
        .prompt_contents(ProviderPromptContentsRequest {
            operation_id: real_op.clone(),
            input_id: InputId::generate(),
            target: session.target.clone(),
            requested_by: session.created_by.clone(),
            approver: session.approver.clone(),
            input: ProviderTurnInput::Prompt(ProviderSubmission::plain(vec![content])),
            busy: PromptBusyPolicy::RefuseBusy,
        })
        .await
        .unwrap();
    let real_settled = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: real_op,
            timeout_seconds: 10.try_into().unwrap(),
        })
        .await
        .unwrap();
    assert!(matches!(
        real_settled.output,
        ConversationOperationWaitOutput::Available { .. }
    ));

    let warm_deadline = clock
        .monotonic_now()
        .checked_add(Duration::from_secs(4 * 60))
        .unwrap();
    clock.not_due_check_now(warm_deadline).await;
    // Simulated time moves in steps shorter than A19's stall allowance, each only after the
    // session log has finished the force it had in flight (its store is free). One jump of
    // four minutes across a real disk write would make that write read as stalled on the
    // injected clock, and the warm prompt would rightly be refused while recording is behind.
    let session_log = runtime
        .provider_test_hub
        .as_ref()
        .and_then(std::sync::Weak::upgrade)
        .and_then(|hub| hub.session_log().cloned())
        .expect("the Host's session log");
    let idle_probe = switchboard_session_events::SessionLogKey::new("keep-warm-idle-probe");
    let step = Duration::from_millis(200);
    for _ in 0..(4 * 60 * 1000 / 200) {
        session_log
            .head(&idle_probe)
            .await
            .expect("the session log answers");
        clock.advance(step).unwrap();
    }

    // Wait for the real Cursor ACP fixture to record the warm prompt frame!
    loop {
        if let Ok(bytes) = tokio::fs::read(&warm_wire).await
            && let Ok(frames) = serde_json::from_slice::<Vec<Value>>(&bytes)
        {
            let warmed = frames.iter().any(|frame| {
                frame.get("method").and_then(Value::as_str) == Some("session/prompt")
                    && frame.pointer("/params/sessionId").and_then(Value::as_str)
                        == Some(CURSOR_SESSION)
                    && frame
                        .pointer("/params/prompt")
                        .and_then(Value::as_array)
                        .is_some_and(|parts| {
                            parts.iter().any(|part| {
                                part.get("text").and_then(Value::as_str) == Some(WARM_PROMPT_TEXT)
                            })
                        })
            });
            if warmed {
                break;
            }
        }
        tokio::task::yield_now().await;
    }

    runtime.shutdown().await.unwrap();
    central.close().await.unwrap();
}

async fn refuses_a_warm_prompt_authorized_for_another_model(
    supervisor: &Arc<crate::ExternalProviderSupervisor>,
    session: &ProviderSessionRecord,
    warm_wire: &Path,
) {
    // Arrange: the live owner confirms the fixture's starting model.
    let owner = supervisor
        .session_owner_for(&session.target)
        .expect("loaded cursor owner");
    let snapshot = owner.snapshots().borrow().clone();
    let provider_session_machines::session_lifecycle_machine::SessionLifecycle::Live { generation } =
        snapshot.lifecycle
    else {
        panic!("expected live cursor session");
    };
    assert_eq!(
        confirmed_session_model(&snapshot.settings),
        Some(SettingValueId("fixture-a".to_owned())),
        "the owner confirms the fixture's starting model"
    );
    let request = ProviderPromptContentsRequest {
        operation_id: OperationId::generate(),
        input_id: InputId::generate(),
        target: session.target.clone(),
        requested_by: session.created_by.clone(),
        approver: session.approver.clone(),
        input: ProviderTurnInput::Prompt(ProviderSubmission::plain(vec![
            PromptContent::text(WARM_PROMPT_TEXT.to_owned()).unwrap(),
        ])),
        busy: PromptBusyPolicy::RefuseBusy,
    };

    // Act: a prompt Central authorized for the other model.
    let acceptance = supervisor
        .submit_warm_owner_prompt(
            request,
            crate::provider_cache_warm::WarmRun {
                owner: snapshot.owner,
                generation,
            },
            tokio_util::sync::CancellationToken::new(),
            WarmModelFence::Authorized(Some(SettingValueId("fixture-b".to_owned()))),
        )
        .await;

    // Assert: unsent, and nothing reached the Cursor ACP process.
    assert!(
        matches!(
            acceptance,
            Ok(crate::session_owner_calls::InputAcceptance::Unsent { .. })
        ),
        "a warm prompt for a model the owner no longer confirms is unsent: {acceptance:?}"
    );
    assert_eq!(warm_prompts_on_wire(warm_wire).await, 0);
}

/// The warm prompts the Cursor ACP fixture has recorded so far.
async fn warm_prompts_on_wire(warm_wire: &Path) -> usize {
    let Ok(bytes) = tokio::fs::read(warm_wire).await else {
        return 0;
    };
    let Ok(frames) = serde_json::from_slice::<Vec<Value>>(&bytes) else {
        return 0;
    };
    frames
        .iter()
        .filter(|frame| {
            frame
                .pointer("/params/prompt")
                .and_then(Value::as_array)
                .is_some_and(|parts| {
                    parts.iter().any(|part| {
                        part.get("text").and_then(Value::as_str) == Some(WARM_PROMPT_TEXT)
                    })
                })
        })
        .count()
}

async fn enroll_mac(
    central: &MachineLinkFixture,
    parent: &Path,
    clock: Arc<ManualClock>,
) -> EnrolledFixtureMac {
    EnrolledFixtureMac::enroll(
        parent,
        CURSOR_SESSION,
        clock,
        central.organization_id.as_str().parse().unwrap(),
        |machine| async move {
            let (enrollment, bearer) = central
                .grant_machine(machine.as_str(), "019f0000-0000-7000-8000-00000000d921")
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

async fn register_and_persist_cursor(
    root: &Path,
    calls: CentralWorkPort,
    clock: &dyn RuntimeClock,
    custody: &KeychainDataKeyCustody,
    session: &ProviderSessionRecord,
) -> CentralSessionId {
    let link = calls.registered_link().unwrap();
    let enrollment = link.enrollment();
    let request: RegisterFleetSession = serde_json::from_value(json!({
        "agentSessionId": CURSOR_SESSION,
        "workspaceId": SESSION_WORKSPACE,
        "agentProgram": "cursor",
        "sessionKind": {"kind": "ordinary"},
        "creator": {"kind": "routerOperator"},
        "mode": {"kind": "initial"},
    }))
    .unwrap();
    let CentralWorkOutcome::Answered(RegisterFleetSessionReply::Registered {
        central_session_id,
        secret,
        ..
    }) = calls
        .call_on::<RegisterFleetSessionRpc>(
            &link,
            enrollment.organization_id.clone(),
            request,
            clock.monotonic_now().after(Duration::from_secs(10)),
        )
        .await
    else {
        panic!("Central must register Cursor session");
    };
    let attachment = ProviderRegistrationAttachment {
        machine_id: enrollment.machine_id.clone(),
        enrollment_id: enrollment.enrollment_id.as_str().parse().unwrap(),
        organization_id: enrollment.organization_id.as_str().parse().unwrap(),
        workspace_id: SESSION_WORKSPACE.parse().unwrap(),
    };
    let sealer = SessionSecretSealer::load(custody).await.unwrap();
    let context = SessionSecretContext::new(
        attachment.machine_id.as_str(),
        attachment.enrollment_id.as_str(),
        CURSOR_SESSION,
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
        switchboard_credentials_store::StoredCredentialHarness::Cursor,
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
    let mut store = ProviderOperationStore::open(&root.join("provider-operations.sqlite"))
        .await
        .unwrap();
    let launch = ProviderRegistrationLaunch {
        agent_program: StoredHarness::Cursor,
        session_kind: StoredSessionKind::Ordinary {},
        creator: ProviderRegistrationCreator::RouterOperator,
    };
    store
        .record_provider_launch(session, &attachment, &launch)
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
    central_session_id
}

fn scripted_cursor_provider(warm_wire: &Path) -> ExternalProviderStartup {
    let binding = ExternalProviderLaunchBinding::cursor(
        node_test_fixture::node_executable().expect("Node"),
        vec![
            node_test_fixture::fixture_program("cursor-settings-agent.ts")
                .display()
                .to_string(),
            "reactive".to_owned(),
            warm_wire.display().to_string(),
        ],
    )
    .unwrap();
    ExternalProviderStartup::Launch(binding)
}

/// The Cursor fixture agent must have started and still be bound before the test loads it.
/// When it is not, the Host published why (its launch or initialize failure, or the binding's
/// retirement); that reason is the failure, not a later `NotFound` at the load.
async fn assert_cursor_binding_started(
    runtime: &CollaborationRuntime,
    session: &ProviderSessionRecord,
    root: &Path,
    clock: Arc<ManualClock>,
) {
    let supervisor = runtime.external_provider_supervisor.as_ref().unwrap();
    if supervisor.has_binding(&session.target.endpoint) {
        return;
    }
    let reader = CollaborationClient::connect_fixture(root, CURSOR_SESSION, clock)
        .await
        .unwrap();
    let published = reader
        .list_endpoints()
        .await
        .unwrap()
        .endpoints
        .into_iter()
        .find(|description| description.endpoint == session.target.endpoint)
        .map(|description| description.availability);
    assert!(
        supervisor.has_binding(&session.target.endpoint),
        "the Cursor fixture agent is not bound; the Host published: {published:?}"
    );
}

async fn load_cursor_provider(runtime: &CollaborationRuntime, session: &ProviderSessionRecord) {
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
    let supervisor = runtime.external_provider_supervisor.as_ref().unwrap();
    let op = OperationId::generate();
    supervisor
        .load(ConversationLoadRequest {
            operation_id: op.clone(),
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
            operation_id: op,
            timeout_seconds: 10.try_into().unwrap(),
        })
        .await
        .unwrap();
    assert!(matches!(
        loaded.output,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Loaded { .. },
        }
    ));
}
