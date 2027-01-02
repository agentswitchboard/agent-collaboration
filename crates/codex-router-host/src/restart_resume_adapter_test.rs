use super::{AcpFixtureScript, LoadRig, SavedChange};
use crate::{
    ExternalProviderRuntime, ExternalProviderSupervisor, ProviderPromptContentsRequest,
    provider_acp_session_loading::{ProviderSessionLoadOutcome, ensure_provider_session_loaded},
    provider_cache_warm::{SupervisorWarmPromptSubmitter, WarmPromptSubmitter, WarmRun},
    provider_test_support::registration_scope,
    restart_interrupted_resumer::{prepare_restart_evidence, record_running_turns},
    session_owner_calls::InputAcceptance,
};
use acp_client_runtime::{McpHttpServer, ProviderModelPicker};
use agent_automation::{
    ProviderAcpEffectEvidence, ProviderSettlementEffect, RouteEffectEvidence, SubmissionEffect,
};
use collaboration_contracts::{LoadPolicy, UnstoredAttemptEvidenceSink};
use collaboration_protocol::{
    MessageDelivery, MessageText, OperationId, ProviderBindingIdentity, ProviderIdentity,
};
use collaboration_runtime::provider_cache_warm::{WarmModelFence, WarmPromptRefusalReason};
use provider_session_machines::session_lifecycle_machine::SessionLifecycle;
use serde_json::json;
use session_event_model::InputId;
use std::sync::Arc;
use switchboard_coordination_ports::schedule_tools::ScheduleRunOutcome;
use switchboard_machine_core_store::{
    AcceptedTurnContext, MACHINE_LOCAL_DATABASE, ScheduleAttemptStore,
};
use switchboard_session_events::{
    ProviderSessionEventHub, RepairedTurn, SessionLogWriter, session_log_input,
};
use switchboard_session_log::SessionLogEventPayload;
use tokio_util::sync::CancellationToken;

const EXPECTED_PROMPT: &str = "The Router restarted while your previous turn was running. Check message_inbox and verify what already completed before re-running commands, then resume your interrupted work.";

async fn recovery_future(
    rig: &LoadRig,
    shutdown: CancellationToken,
) -> futures_util::future::BoxFuture<'static, ()> {
    let key =
        session_log_input(&ProviderIdentity::session_to_board(&rig.target).unwrap()).session_key;
    let turns = [2, 1].map(|time| RepairedTurn {
        session: key.clone(),
        turn_id: format!("turn-{time}").parse().unwrap(),
        agent_turn_id: None,
        started_at_ms: time,
    });
    let evidence = prepare_restart_evidence(rig.root.path(), &turns, None, None)
        .await
        .unwrap();
    evidence.into_recovery_task(
        Arc::downgrade(&rig.supervisor),
        Arc::downgrade(&rig.store),
        rig.ownership.clone(),
        None,
        None,
        shutdown,
    )
}

#[tokio::test]
async fn human_session_loads_and_receives_one_prompt_for_two_repaired_turns() {
    let rig = LoadRig::with_recovery(false, true).await;
    rig.ownership.release.notify_one();
    tokio::spawn(recovery_future(&rig, CancellationToken::new()).await)
        .await
        .unwrap();
    assert_recovery_prompt(&rig).await;
}

async fn assert_recovery_prompt(rig: &LoadRig) {
    assert!(rig.supervisor.owner_session_snapshot(&rig.target).is_some());
    wait_for_end(&rig.supervisor, rig).await;
    let wire = std::fs::read_to_string(rig.root.path().join("wire.jsonl")).unwrap();
    let frames: Vec<serde_json::Value> = wire
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(frames.len(), 2);
    assert_eq!(
        frames.first().and_then(|f| f.get("method")).unwrap(),
        "session/load"
    );
    assert_eq!(
        frames.last().and_then(|f| f.get("method")).unwrap(),
        "session/prompt"
    );
    assert_eq!(frames[1]["params"]["prompt"][0]["text"], EXPECTED_PROMPT);
    rig.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn delegate_and_closed_human_never_start_a_load() {
    for human in [false, true] {
        let rig = LoadRig::with_recovery(false, human).await;
        if human {
            rig.save(SavedChange::Close).await;
        }
        rig.ownership.release.notify_one();
        tokio::spawn(recovery_future(&rig, CancellationToken::new()).await)
            .await
            .unwrap();
        assert!(rig.supervisor.owner_session_snapshot(&rig.target).is_none());
        rig.supervisor.shutdown().await.unwrap();
        assert!(!rig.root.path().join("wire.jsonl").exists());
    }
}

#[tokio::test]
async fn cancellation_drops_a_blocked_store_lookup() {
    let rig = LoadRig::with_recovery(false, true).await;
    // Let startup fork cleanup release its store reference before measuring recovery.
    rig.supervisor.drain_fixture_operation_tasks().await;
    let lock = rig.store.lock().await;
    let before = Arc::strong_count(&rig.store);
    let shutdown = CancellationToken::new();
    let mut task = recovery_future(&rig, shutdown.clone()).await;
    assert!(futures_util::poll!(&mut task).is_pending());
    assert_eq!(Arc::strong_count(&rig.store), before + 1);
    shutdown.cancel();
    tokio::spawn(task).await.unwrap();
    assert_eq!(Arc::strong_count(&rig.store), before);
    drop(lock);
    rig.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn accepted_schedule_prevents_a_provider_load() {
    let rig = LoadRig::with_recovery(false, true).await;
    let path = rig.root.path().join(MACHINE_LOCAL_DATABASE);
    let mut store = ScheduleAttemptStore::open(&path).await.unwrap();
    let run = "019f0000-0000-7000-8000-000000000004"
        .to_owned()
        .try_into()
        .unwrap();
    let attempt = 1.try_into().unwrap();
    let now = "2030-01-01T12:00:00Z".parse().unwrap();
    store.admit_and_claim(&run, attempt, now).await.unwrap();
    let context = AcceptedTurnContext {
        session_id: rig.target.session_id.clone().into(),
        endpoint_id: rig.target.endpoint.endpoint_id.clone().into(),
        turn_id: None,
        deadline_at_ms: now.timestamp_millis() + 1_000,
    };
    store
        .record_with_context(
            &run,
            attempt,
            &ScheduleRunOutcome::TurnAccepted { accepted_at: now },
            now,
            Some(&context),
        )
        .await
        .unwrap();
    store.close().await.unwrap();
    rig.ownership.release.notify_one();
    let recovery = recovery_future(&rig, CancellationToken::new()).await;
    recovery.await;
    assert!(rig.supervisor.owner_session_snapshot(&rig.target).is_none());
    rig.supervisor.shutdown().await.unwrap();
    assert!(!rig.root.path().join("wire.jsonl").exists());
}

#[derive(Clone, Copy, Debug)]
enum InterruptedInput {
    Prompt,
    Delivery,
    Warm,
    PromptAfterWarm,
}

fn interrupted_binding() -> ProviderBindingIdentity {
    // Startup retains the service ID but changes epoch. Same-epoch uncertainty
    // would correctly block another prompt after the interrupted dispatch.
    let mut binding = ExternalProviderSupervisor::schedule_fixture_binding();
    binding.generation.service_epoch = "019f0000-0000-7000-8000-000000000005"
        .to_owned()
        .try_into()
        .unwrap();
    binding
}

async fn recording_supervisor(
    rig: &LoadRig,
    log: Arc<SessionLogWriter>,
    origin: InterruptedInput,
    gate_sock: Option<&std::path::Path>,
) -> Arc<ExternalProviderSupervisor> {
    let binding = interrupted_binding();
    let id = json!({"sessionId": rig.target.session_id});
    let mut script = AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion": 1}))
        .respond(
            "init",
            json!({"protocolVersion": 1, "agentCapabilities": {
                "loadSession": true, "mcpCapabilities": {"http": true},
                "sessionCapabilities": {"close": {}}
            }}),
        )
        .expect_request("load", "session/load", id.clone())
        .respond("load", json!({}));
    if matches!(origin, InterruptedInput::PromptAfterWarm) {
        script = script
            .expect_request("warm", "session/prompt", id.clone())
            .respond("warm", json!({"stopReason": "end_turn"}));
    }
    script = script.expect_recorded_request(
        "interrupted",
        "session/prompt",
        id,
        &rig.root.path().join("interrupted.jsonl"),
    );
    if let Some(socket) = gate_sock {
        script = script
            .wait_for_socket_signal(socket)
            .respond("interrupted", json!({"stopReason": "end_turn"}));
    }
    let (supervisor, _) = logged_supervisor(rig, log, script, binding).await;
    rig.ownership.release.notify_one();
    assert_eq!(
        ensure_provider_session_loaded(
            &supervisor,
            &rig.store,
            rig.ownership.as_ref(),
            &rig.target,
            LoadPolicy::MayLoad,
        )
        .await,
        ProviderSessionLoadOutcome::Ready
    );
    supervisor
}

async fn logged_supervisor(
    rig: &LoadRig,
    log: Arc<SessionLogWriter>,
    script: AcpFixtureScript,
    binding: ProviderBindingIdentity,
) -> (
    Arc<ExternalProviderSupervisor>,
    Arc<ProviderSessionEventHub>,
) {
    let endpoint =
        serde_json::from_value(serde_json::to_value(&binding.endpoint).unwrap()).unwrap();
    let hub = Arc::new(
        ProviderSessionEventHub::new(rig.clock.clone(), registration_scope(rig.store.clone()))
            .with_session_log(log),
    );
    let mut runtime = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
        script.launch(),
        ProviderModelPicker::Standard,
        vec![McpHttpServer::new("fixture", "http://127.0.0.1:1/mcp")],
        hub.clone(),
        endpoint,
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        rig.clock.clone(),
    )
    .await
    .unwrap();
    runtime.fixture_store = Some(rig.store.clone());
    let supervisor = ExternalProviderSupervisor::with_fixture_hub(
        vec![runtime.into_binding(binding)],
        rig.store.clone(),
        hub.clone(),
        rig.clock.clone(),
    )
    .unwrap();
    (Arc::new(supervisor), hub)
}

async fn submit_warm(
    rig: &LoadRig,
    supervisor: &Arc<ExternalProviderSupervisor>,
    input: InputId,
) -> Result<(), WarmPromptRefusalReason> {
    let snapshot = supervisor.owner_session_snapshot(&rig.target).unwrap();
    let SessionLifecycle::Live { generation } = snapshot.lifecycle else {
        panic!("expected a loaded session");
    };
    SupervisorWarmPromptSubmitter::new(supervisor.clone(), rig.store.clone())
        .submit_warm_prompt(
            rig.target.clone(),
            WarmRun {
                owner_seq: 1,
                owner: snapshot.owner,
                generation,
            },
            0,
            input,
            CancellationToken::new(),
            WarmModelFence::AnyModel,
        )
        .await
}

#[tokio::test]
async fn refused_warm_id_commit_never_dispatches_the_prompt() {
    let rig = LoadRig::with_recovery(false, true).await;
    rig.ownership.release.notify_one();
    assert_eq!(
        ensure_provider_session_loaded(
            &rig.supervisor,
            &rig.store,
            rig.ownership.as_ref(),
            &rig.target,
            LoadPolicy::MayLoad,
        )
        .await,
        ProviderSessionLoadOutcome::Ready
    );
    rig.store
        .lock()
        .await
        .refuse_next_statement_commit_for_test();
    let result = submit_warm(&rig, &rig.supervisor, InputId::generate()).await;
    assert!(matches!(result, Err(WarmPromptRefusalReason::Unknown)));
    assert_eq!(saved_warm_input(&rig).await, None);
    rig.supervisor.shutdown().await.unwrap();
    let wire = std::fs::read_to_string(rig.root.path().join("wire.jsonl")).unwrap();
    assert_eq!(wire.lines().count(), 1);
    assert!(wire.contains("session/load"));
}

async fn saved_warm_input(rig: &LoadRig) -> Option<String> {
    rig.store
        .lock()
        .await
        .last_warm_input_id(&rig.target)
        .await
        .unwrap()
}

async fn submit_interrupted(
    rig: &LoadRig,
    supervisor: &Arc<ExternalProviderSupervisor>,
    origin: InterruptedInput,
    input: InputId,
) {
    let record = rig
        .store
        .lock()
        .await
        .session_record(&rig.target)
        .await
        .unwrap()
        .unwrap();
    let attempt = agent_automation::AttemptId::generate();
    let request = ProviderPromptContentsRequest::from_prepared_push(
        OperationId::try_from(attempt.as_str().to_owned()).unwrap(),
        input.clone(),
        rig.target.clone(),
        record.created_by,
        record.approver,
        &MessageText::try_from("resume this work".to_owned()).unwrap(),
    )
    .unwrap();
    match origin {
        InterruptedInput::Warm => submit_warm(rig, supervisor, input).await.unwrap(),
        InterruptedInput::Prompt | InterruptedInput::PromptAfterWarm => {
            if matches!(origin, InterruptedInput::PromptAfterWarm) {
                let warm = InputId::generate();
                assert_ne!(warm, input);
                submit_warm(rig, supervisor, warm.clone()).await.unwrap();
                wait_for_end(supervisor, rig).await;
                assert_eq!(saved_warm_input(rig).await.as_deref(), Some(warm.as_str()));
            }
            supervisor.prompt_contents(request).await.unwrap();
        }
        InterruptedInput::Delivery => {
            let binding = interrupted_binding();
            let effect = RouteEffectEvidence::ProviderAcp(ProviderAcpEffectEvidence {
                target: rig.target.clone(),
                generation: binding.generation,
                binding: String::from(binding.binding_id).try_into().unwrap(),
                attempt_id: attempt,
                submission: SubmissionEffect::Dispatching,
                settlement: ProviderSettlementEffect::NotObserved,
            });
            let accepted = supervisor
                .submit_evidenced_delivery(
                    request,
                    MessageDelivery::Auto,
                    None,
                    &UnstoredAttemptEvidenceSink,
                    effect,
                )
                .await
                .unwrap();
            assert!(matches!(accepted, InputAcceptance::Started));
        }
    }
}

async fn wait_for_end(supervisor: &ExternalProviderSupervisor, rig: &LoadRig) {
    let owner = supervisor
        .session_owner_for(&rig.target)
        .expect("expected the interrupted human session to load");
    let mut snapshots = owner.snapshots();
    snapshots
        .wait_for(|snapshot| snapshot.last_live_turn.is_some())
        .await
        .unwrap();
}

async fn bounded<T>(stage: &str, work: impl Future<Output = T>) -> T {
    tokio::select! {
        biased;
        result = Box::pin(work) => result,
        () = async {
            for _ in 0..250_000 {
                tokio::task::yield_now().await;
            }
        } => panic!("no progress during {stage}"),
    }
}

#[path = "restart_recovery_log_test.rs"]
mod recovery_log;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stop {
    Crash,
    CrashAfterSnapshot,
    Graceful,
}

async fn check_restart(origin: InterruptedInput, mode: Stop) {
    let mut rig = LoadRig::with_recovery(false, true).await;
    rig.supervisor.shutdown().await.unwrap();
    let rig = &mut rig;
    let path = rig.root.path().join("log.sqlite");
    let (log, task) = SessionLogWriter::open(&path, rig.clock.clone(), Default::default())
        .await
        .unwrap();
    log.run_startup_recovery().await.unwrap();
    let stop = CancellationToken::new();
    let mut writer = tokio::spawn(task.run(stop.clone()));
    let (supervisor, key, history, turn, input) =
        recovery_log::start_held_turn(rig, &log, origin, None).await;
    if mode != Stop::Crash {
        record_running_turns(&supervisor, &rig.store).await;
        recovery_log::assert_pending_turn(rig, &turn).await;
    }
    let mut shutdown = if mode == Stop::Graceful {
        Box::pin(supervisor.shutdown()) as futures_util::future::BoxFuture<'_, _>
    } else {
        // Freeze durable state before teardown can append a turn end.
        stop.cancel();
        bounded("writer shutdown", &mut writer).await.unwrap();
        Box::pin(supervisor.shutdown_with_stop_now(&stop))
    };
    assert!(futures_util::poll!(&mut shutdown).is_pending());
    // The held ACP reply cannot drain. Advance the owner's open-reply budget.
    rig.clock
        .advance(std::time::Duration::from_secs(10))
        .unwrap();
    bounded("supervisor shutdown", shutdown).await.unwrap();
    drop(supervisor);
    if mode == Stop::Graceful {
        stop.cancel();
        bounded("writer shutdown", writer).await.unwrap();
    }
    log.close_log(&CancellationToken::new()).await.unwrap();
    drop(log);

    let (reopened, task) = SessionLogWriter::open(&path, rig.clock.clone(), Default::default())
        .await
        .unwrap();
    let report = reopened.run_startup_recovery().await.unwrap();
    if mode == Stop::Graceful {
        assert!(report.closed_turns.is_empty());
        assert!(reopened.events_after(&history, 0, 100).await.unwrap().iter().any(|e| matches!(
            &e.record.payload,
            SessionLogEventPayload::TurnEnded { turn_id, outcome: switchboard_session_log::TurnEndOutcome::Lost } if turn_id == &turn
        )));
    } else {
        assert_eq!(report.closed_turns.len(), 1);
        assert_eq!(report.closed_turns[0].turn_id, turn);
        assert_eq!(
            report.closed_turns[0].agent_turn_id.as_deref(),
            Some(input.as_str())
        );
    }
    match origin {
        InterruptedInput::Warm => {
            assert_eq!(saved_warm_input(rig).await.as_deref(), Some(input.as_str()));
        }
        InterruptedInput::PromptAfterWarm => {
            assert_ne!(saved_warm_input(rig).await.unwrap(), input.as_str());
        }
        InterruptedInput::Prompt | InterruptedInput::Delivery => {
            assert_eq!(saved_warm_input(rig).await, None);
        }
    }
    let binding = ExternalProviderSupervisor::schedule_fixture_binding();
    assert_ne!(binding.generation, interrupted_binding().generation);
    let stop = CancellationToken::new();
    let writer = tokio::spawn(task.run(stop.clone()));
    let hub = recovery_log::attach_recovery_provider(rig, reopened.clone(), binding).await;
    let evidence = prepare_restart_evidence(
        rig.root.path(),
        &report.closed_turns,
        Some(&rig.store),
        Some(&reopened),
    )
    .await
    .unwrap();
    if mode == Stop::CrashAfterSnapshot {
        assert_eq!(evidence.turns_for_test(), report.closed_turns);
    }
    rig.ownership.release.notify_one();
    // Only the recording supervisor has loaded this session so far.
    assert!(rig.supervisor.owner_session_snapshot(&rig.target).is_none());
    let recovery = evidence.into_recovery_task(
        Arc::downgrade(&rig.supervisor),
        Arc::downgrade(&rig.store),
        rig.ownership.clone(),
        Some(hub),
        Some(reopened.clone()),
        CancellationToken::new(),
    );
    bounded("recovery", recovery).await;

    if matches!(origin, InterruptedInput::Warm) {
        assert!(rig.supervisor.owner_session_snapshot(&rig.target).is_none());
        rig.supervisor.shutdown().await.unwrap();
        assert!(!rig.root.path().join("wire.jsonl").exists());
    } else {
        bounded("recovery prompt", assert_recovery_prompt(rig)).await;
        recovery_log::assert_saved_message(&reopened, &key, &turn).await;
    }
    assert!(
        prepare_restart_evidence(rig.root.path(), &[], Some(&rig.store), Some(&reopened))
            .await
            .is_none()
    );
    stop.cancel();
    bounded("recovery writer shutdown", writer).await.unwrap();
    reopened.close_log(&CancellationToken::new()).await.unwrap();
}

#[tokio::test]
async fn conversation_prompt_resumes_without_a_saved_user_item() {
    Box::pin(check_restart(InterruptedInput::Prompt, Stop::Crash)).await;
}

#[tokio::test]
async fn evidenced_delivery_resumes_without_a_saved_user_item() {
    Box::pin(check_restart(InterruptedInput::Delivery, Stop::Crash)).await;
}

#[tokio::test]
async fn interrupted_warm_skips_load_but_the_next_real_prompt_resumes() {
    Box::pin(check_restart(InterruptedInput::Warm, Stop::Crash)).await;
    Box::pin(check_restart(
        InterruptedInput::PromptAfterWarm,
        Stop::Crash,
    ))
    .await;
}

#[tokio::test]
async fn crash_after_shutdown_snapshot_keeps_only_the_repaired_turn() {
    Box::pin(check_restart(
        InterruptedInput::Prompt,
        Stop::CrashAfterSnapshot,
    ))
    .await;
}

#[tokio::test]
async fn graceful_restart_resumes_once_after_the_log_closed_the_turn() {
    Box::pin(check_restart(InterruptedInput::Prompt, Stop::Graceful)).await;
}

#[tokio::test]
async fn graceful_restart_during_keep_warm_never_loads() {
    Box::pin(check_restart(InterruptedInput::Warm, Stop::Graceful)).await;
}

#[tokio::test]
async fn owner_unsent_refunds_the_reserved_warm_ping() {
    let rig = LoadRig::with_recovery(false, true).await;
    rig.ownership.release.notify_one();
    assert_eq!(
        ensure_provider_session_loaded(
            &rig.supervisor,
            &rig.store,
            rig.ownership.as_ref(),
            &rig.target,
            LoadPolicy::MayLoad
        )
        .await,
        ProviderSessionLoadOutcome::Ready
    );
    let snapshot = rig.supervisor.owner_session_snapshot(&rig.target).unwrap();
    let SessionLifecycle::Live { generation } = snapshot.lifecycle else {
        panic!("loaded session")
    };
    let before = {
        let mut store = rig.store.lock().await;
        store
            .record_last_real_turn_ended_at(&rig.target, 1)
            .await
            .unwrap();
        store.warm_progress(&rig.target).await.unwrap().unwrap()
    };
    let input = InputId::generate();
    let stale = WarmRun {
        owner_seq: 1,
        owner: snapshot.owner,
        generation: provider_session_machines::SessionGeneration::from_number(
            generation.number() + 1,
        ),
    };
    let result = SupervisorWarmPromptSubmitter::new(rig.supervisor.clone(), rig.store.clone())
        .submit_warm_prompt(
            rig.target.clone(),
            stale,
            0,
            input.clone(),
            CancellationToken::new(),
            WarmModelFence::AnyModel,
        )
        .await;
    assert_eq!(result, Err(WarmPromptRefusalReason::OwnerRefused));
    assert_eq!(
        saved_warm_input(&rig).await.as_deref(),
        Some(input.as_str()),
        "the pre-send reservation committed"
    );
    assert_eq!(
        rig.store
            .lock()
            .await
            .warm_progress(&rig.target)
            .await
            .unwrap(),
        Some(before),
        "Unsent must restore both the prior count and prior end"
    );
    rig.supervisor.shutdown().await.unwrap();
    assert!(
        !std::fs::read_to_string(rig.root.path().join("wire.jsonl"))
            .unwrap()
            .contains("session/prompt")
    );
}
