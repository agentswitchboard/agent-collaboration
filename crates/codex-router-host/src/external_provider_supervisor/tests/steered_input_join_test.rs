//! A steered API prompt joins the running turn correctly (D1 R12). V22 (Lead
//! 2026-11-16): it is taken under the input ID its request carried. The
//! request comes in through the supervisor's API backend
//! (`ProviderConversationBackend::prompt`, what the API service calls with the
//! caller's request) with a chosen input ID; the session's hub must record
//! InputAccepted with exactly that ID. Review F3 follow-up: it names the joined
//! turn's approver even when that turn ended before the steer read it.

use super::*;
use router_clock::ClockNow as _;

use session_event_model::SessionEvent;

#[path = "provider_prompt_wire_test.rs"]
mod provider_prompt_wire;

#[path = "managed_notice_test.rs"]
mod managed_notice;

#[path = "cancel_after_turn_test.rs"]
mod cancel_after_turn_tests;

/// A steering agent that holds its first turn open, on a supervisor whose
/// session is recorded on a real hub.
async fn create_test_session(
    supervisor: &ExternalProviderSupervisor,
    expected: &SessionRef,
    cwd: &std::path::Path,
) {
    let operation_id = OperationId::generate();
    supervisor
        .create(ConversationCreateRequest {
            session_kind: None,
            operation_id: operation_id.clone(),
            endpoint: expected.endpoint.clone(),
            generation: None,
            working_directory: ProviderWorkingDirectory::try_from(cwd.display().to_string())
                .expect("fixture working directory"),
            created_by: requester().into(),
            approver: requester().into(),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            settings: Some(collaboration_protocol::ProviderRequestedSettings {
                mode: Some("auto".to_owned()),
                ..Default::default()
            }),
            work_roots: Vec::new(),

            target_machine_id: None,
            full_access_approval_id: None,
        })
        .await
        .expect("admit fixture create");
    let created = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: PositiveSeconds::try_from(10).expect("bound"),
        })
        .await
        .expect("settle fixture create");
    assert!(
        matches!(
            &created.output,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::Created { target, .. },
            } if target == expected
        ),
        "created fixture identity: {:?}",
        created.output
    );
}

struct SteeringSession {
    _root: tempfile::TempDir,
    receipt: std::path::PathBuf,
    target: SessionRef,
    hub: Arc<switchboard_session_events::ProviderSessionEventHub>,
    hub_target: message_board::SessionRef,
    supervisor: Arc<ExternalProviderSupervisor>,
}

async fn steering_session() -> SteeringSession {
    steering_session_on(
        "cursor-settings-agent.ts",
        "reactive-session-1",
        |receipt| {
            vec![
                "reactive".to_owned(),
                receipt.display().to_string(),
                "hold-first-prompt-open".to_owned(),
                "advertise-steering".to_owned(),
            ]
        },
    )
    .await
}

/// A steering session on `program`, whose first session is `session_id`,
/// launched with the arguments `arguments` gives for its receipt.
async fn steering_session_on(
    program: &str,
    session_id: &str,
    arguments: impl FnOnce(&std::path::Path) -> Vec<String>,
) -> SteeringSession {
    steering_session_on_clock(
        program,
        session_id,
        arguments,
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .await
}

async fn steering_session_on_clock(
    program: &str,
    session_id: &str,
    arguments: impl FnOnce(&std::path::Path) -> Vec<String>,
    clock: Arc<dyn router_clock::RuntimeClock>,
) -> SteeringSession {
    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("wire.json");
    let target = SessionRef {
        endpoint: endpoint(),
        session_id: SessionId::try_from(session_id.to_owned()).expect("session"),
    };
    let store = Arc::new(Mutex::new(
        ProviderOperationStore::open(&root.path().join("operations.sqlite"))
            .await
            .expect("store"),
    ));
    let hub = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
        clock.clone(),
        crate::provider_test_support::registration_scope(Arc::clone(&store)),
    ));
    let hub_target: message_board::SessionRef =
        serde_json::from_value(serde_json::to_value(&target).expect("target JSON"))
            .expect("hub target");
    let runtime = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
        crate::external_provider_runtime::acp_scripted_fixture::launch_fixture_agent(
            program,
            arguments(&receipt),
        ),
        acp_client_runtime::ProviderModelPicker::Standard,
        vec![acp_client_runtime::McpHttpServer::new(
            "fixture",
            "http://127.0.0.1:1/mcp",
        )],
        Arc::clone(&hub),
        hub_target.endpoint.clone(),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        clock.clone(),
    )
    .await
    .expect("fixture provider");
    let supervisor = Arc::new(
        ExternalProviderSupervisor::new_with_hub(
            vec![runtime.into_binding(binding())],
            Arc::clone(&store),
            Some(hub.clone()),
            None,
            clock,
        )
        .expect("supervisor"),
    );
    create_test_session(&supervisor, &target, root.path()).await;
    SteeringSession {
        _root: root,
        receipt,
        target,
        hub,
        hub_target,
        supervisor,
    }
}

fn send_race_arguments(receipt: &std::path::Path, behavior: &str) -> Vec<String> {
    vec![
        "send-race".into(),
        receipt.display().to_string(),
        behavior.into(),
    ]
}

#[tokio::test]
async fn busy_with_steering_uses_the_running_owner_answer_after_the_turn_ends() {
    use provider_session_machines::session_refusal_answers::session_busy_answer;

    let rig = steering_session_on_clock(
        "provider-steering-agent.ts",
        "fixture-session",
        |receipt| send_race_arguments(receipt, "first-turn-ends-max-tokens"),
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
    )
    .await;
    let prompt = |text: &str| ConversationPromptRequest {
        delivery: collaboration_protocol::MessageDelivery::Auto,
        operation_id: OperationId::generate(),
        input_id: None,
        target: rig.target.clone(),
        generation: None,
        requested_by: rig.target.clone().into(),
        approver: rig.target.clone().into(),
        prompt: collaboration_protocol::MessageContent::HumanUser {
            text: MessageText::try_from(text.to_owned()).expect("prompt text"),
        },
    };
    rig.supervisor
        .prompt(prompt("held foreground"))
        .await
        .expect("foreground admitted");
    while recorded_requests(&rig.receipt, "session/prompt") == 0 {
        tokio::task::yield_now().await;
    }
    let snapshot = rig
        .supervisor
        .owner_session_snapshot(&rig.target)
        .expect("live snapshot");
    let steer = snapshot
        .projection
        .capabilities
        .as_ref()
        .is_some_and(|report| report.steer);
    assert!(steer, "fixture advertises steering");
    let mut direct =
        super::provider_prompt_contents::ProviderPromptContentsRequest::from_prompt_request(
            prompt("direct request"),
        )
        .expect("input");
    direct.busy = super::provider_prompt_contents::PromptBusyPolicy::RefuseBusy;
    let operation = direct.operation_id.clone();
    let runtime =
        crate::provider_test_support::fixture_runtime_for(&rig.supervisor, &rig.target.endpoint)
            .expect("runtime");
    let acknowledgement = runtime.preparation_fixture.pause_delivery_ack(false);
    let refused = rig.supervisor.prompt_contents(direct);
    tokio::pin!(refused);
    tokio::select! {
        result = acknowledgement.reached => { let _observed = result.expect("the owner refused the command"); },
        result = &mut refused => panic!("refusal was rendered early: {result:?}"),
    }
    node_test_fixture::release_fixture(&rig.receipt, ".release").expect("release foreground");
    let owner = rig
        .supervisor
        .session_owner_for(&rig.target)
        .expect("session owner");
    owner
        .snapshots()
        .wait_for(|snapshot| {
            snapshot.turn == provider_session_machines::session_turn_machine::SessionTurn::Idle
        })
        .await
        .expect("the later watch value is idle");
    acknowledgement
        .release
        .send(())
        .expect("render the refusal");
    let failure = match refused.await {
        Ok(_) => rig
            .supervisor
            .wait(ConversationOperationWaitRequest {
                operation_id: operation,
                timeout_seconds: PositiveSeconds::try_from(5).expect("wait budget"),
            })
            .await
            .expect_err("direct prompt can't take the running turn"),
        Err(failure) => failure,
    };
    assert_eq!(failure.kind, ConversationOperationFailureKind::Busy);
    let answer = String::from(failure.message);
    assert_eq!(
        answer,
        "a turn is running; steer it, queue the message or cancel the turn"
    );
    assert_eq!(
        answer,
        session_busy_answer(&snapshot.lifecycle, snapshot.turn, steer)
    );
    rig.supervisor.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn a_fenced_setting_uses_the_setting_in_progress_answer() {
    use collaboration_protocol::{
        ProviderSettingName, ProviderSettingsAcceptRequest, ProviderSettingsFailureKind,
        ProviderSettingsSetRequest,
    };
    use provider_session_machines::{
        session_refusal_answers::{SettingWaitObservation, setting_in_progress_answer},
        session_setting_machine::{SessionSetting, SettingValueId, UnresolvedCause},
    };
    use router_clock::ClockNow as _;

    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let rig = steering_session_on_clock(
        "provider-steering-agent.ts",
        "fixture-session",
        |receipt| send_race_arguments(receipt, "hold-effort-change"),
        clock.clone(),
    )
    .await;
    let request = ProviderSettingsSetRequest {
        target: rig.target.clone(),
        actor: requester().into(),
        setting: ProviderSettingName::Effort,
        full_access_approval_id: None,
        value: "high".into(),
    };
    let first = rig.supervisor.settings_set(request.clone());
    tokio::pin!(first);
    tokio::select! {
        () = async {
            while recorded_requests(&rig.receipt, "session/set_config_option") == 0 {
                tokio::task::yield_now().await;
            }
        } => {}
        result = &mut first => panic!("the first setting must wait for its held reply: {result:?}"),
    }
    let budget = std::time::Duration::from_secs(30);
    clock
        .not_due_check_now(clock.monotonic_now().after(budget))
        .await;
    clock
        .advance(budget)
        .expect("expire the first setting reply");
    assert_eq!(
        first
            .await
            .expect_err("the setting outcome is unknown")
            .kind,
        ProviderSettingsFailureKind::OutcomeUnknown
    );
    let failure = rig
        .supervisor
        .settings_set(request)
        .await
        .expect_err("the same kind is still fenced");
    assert_eq!(failure.kind, ProviderSettingsFailureKind::Busy);
    assert_eq!(
        failure.message,
        "a setting change is in progress; wait for the earlier write's reply"
    );
    assert_eq!(
        failure.message,
        setting_in_progress_answer(
            Some(&SessionSetting::Unresolved {
                cause: UnresolvedCause::OutcomeUnknown,
                observed: SettingValueId("medium".into()),
            }),
            |_| false,
            SettingWaitObservation::EarlierWriteReply,
        )
    );
    let accept = rig
        .supervisor
        .settings_accept(ProviderSettingsAcceptRequest {
            target: rig.target.clone(),
            actor: requester().into(),
        })
        .await
        .expect_err("the unknown outcome also prevents accepting settings");
    assert_eq!(accept.kind, ProviderSettingsFailureKind::OutcomeUnknown);
    assert_eq!(
        recorded_requests(&rig.receipt, "session/set_config_option"),
        1
    );
    node_test_fixture::release_fixture(&rig.receipt, ".setting-release")
        .expect("release first reply");
    rig.supervisor.shutdown().await.expect("shutdown");
}

/// Oracle: D1 spec R12 and V22, "the operation's input ID equals the input ID
/// of the session event that took the message (InputAccepted or
/// TurnStarted)": a prompt sent while a turn runs, carrying input ID X, is
/// steered, and the hub's InputAccepted for it carries X, never a fresh ID.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn steered_prompt_is_accepted_under_its_requests_input_id() {
    // Arrange: a running turn on a steering agent, recorded on a real hub.
    let SteeringSession {
        _root,
        receipt,
        target,
        hub,
        hub_target,
        supervisor,
    } = steering_session().await;
    let held = OperationId::generate();
    supervisor
        .prompt(ConversationPromptRequest {
            delivery: collaboration_protocol::MessageDelivery::Auto,
            operation_id: held.clone(),
            input_id: None,
            target: target.clone(),
            generation: None,
            requested_by: target.clone().into(),
            approver: target.clone().into(),
            prompt: collaboration_protocol::MessageContent::HumanUser {
                text: MessageText::try_from("first".to_owned()).expect("prompt"),
            },
        })
        .await
        .expect("held prompt admitted");
    while recorded_requests(&receipt, "session/prompt") < 1 {
        tokio::task::yield_now().await;
    }

    // Act: the caller's request names its own input ID. The hub is followed
    // from before the send: it publishes the acceptance on its own schedule.
    let mut followed = hub
        .attach_loaded_live(&hub_target)
        .await
        .expect("hub attachment");
    let chosen = session_event_model::InputId::generate();
    let steered = supervisor
        .prompt(ConversationPromptRequest {
            delivery: collaboration_protocol::MessageDelivery::Auto,
            operation_id: OperationId::generate(),
            input_id: Some(chosen.clone()),
            target: target.clone(),
            generation: None,
            requested_by: target.clone().into(),
            approver: target.clone().into(),
            prompt: collaboration_protocol::MessageContent::HumanUser {
                text: MessageText::try_from("steer me".to_owned()).expect("prompt"),
            },
        })
        .await;
    let accepted = loop {
        if let Some(input) = followed
            .snapshot
            .iter()
            .find_map(|observed| match &observed.event {
                SessionEvent::InputAccepted { input_id, .. } => Some(input_id.clone()),
                _ => None,
            })
        {
            break vec![input];
        }
        match followed
            .receiver
            .recv()
            .await
            .expect("the hub follows the turn")
            .event
        {
            SessionEvent::InputAccepted { input_id, .. } => break vec![input_id],
            SessionEvent::ResyncRequired { replay_epoch } => {
                followed = hub
                    .attach_loaded_live(&hub_target)
                    .await
                    .expect("follow the current epoch");
                assert!(followed.epoch >= replay_epoch);
            }
            _ => {}
        }
    };
    node_test_fixture::release_fixture(&receipt, ".release").expect("release the turn");
    let held = supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: held,
            timeout_seconds: PositiveSeconds::try_from(5).expect("bound"),
        })
        .await;
    let steers = recorded_requests(&receipt, "_session/steering");
    let stopped = supervisor.shutdown().await;

    // Assert: steered once, and accepted under the request's own input ID.
    assert!(steered.is_ok(), "the prompt was taken: {steered:?}");
    assert_eq!(steers, 1, "one steer reached the agent");
    assert_eq!(
        accepted,
        vec![chosen],
        "the running turn took it under the request's input ID"
    );
    assert!(held.is_ok(), "the held turn ran to its end: {held:?}");
    stopped.expect("supervisor shutdown");
}

/// Oracle: D1 spec R12 and program design C1, "the result names the running
/// turn's approver when it differs from the requested one", with the review's
#[path = "steer_approver_race_test.rs"]
mod steer_approver_race_test;

fn human(id: &str) -> collaboration_protocol::ProviderIdentity {
    serde_json::from_value(serde_json::json!({"kind": "human", "humanId": id})).expect("human")
}

/// Requests with `method` the fixture read, from its receipt.
fn recorded_requests(receipt: &std::path::Path, method: &str) -> usize {
    std::fs::read(receipt)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Vec<serde_json::Value>>(&bytes).ok())
        .map_or(0, |requests| {
            requests
                .iter()
                .filter(|request| {
                    request.get("method").and_then(serde_json::Value::as_str) == Some(method)
                })
                .count()
        })
}
