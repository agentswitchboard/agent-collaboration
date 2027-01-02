use super::*;
use crate::{
    ExternalProviderRuntime, external_provider_runtime::acp_scripted_fixture::launch_fixture_agent,
};
use switchboard_session_store::store_fixture::StoreFixture;

use collaboration_protocol::{ConversationBindingIdentity, OperationId, ProviderOperationKind};
use provider_session_machines::{
    session_lifecycle_machine::{CloseAttempt, RestoreVia, SessionLifecycle},
    session_owner::{
        CloseOutcome, OwnerInput, PromptAdmission, RestoreDisposition, SessionOwnerCommand,
        SessionOwnerReply,
    },
    session_turn_machine::TurnId,
};
use session_event_model::{InputId, PreparedPrompt, PromptContent, SessionState};
use switchboard_session_store_contracts::ProviderOperationAdmission;

async fn operation(
    fixture: &StoreFixture<router_clock::ManualClock>,
    target: &SessionRef,
    kind: ProviderOperationKind,
) -> Uuid {
    let uuid = Uuid::now_v7();
    let operation = OperationId::try_from(uuid.to_string()).expect("operation ID");
    let mut store = fixture.store.lock().await;
    store
        .admit(ProviderOperationAdmission {
            operation_id: operation.clone(),
            operation_kind: kind,
            binding: ConversationBindingIdentity::ExternalProvider {
                binding: fixture.binding.clone(),
            },
            admitted_at_ms: 0,
        })
        .await
        .expect("reserve operation");
    store
        .record_target(&operation, target, 0)
        .await
        .expect("record target");
    uuid
}

#[tokio::test]
async fn owner_door_uses_the_real_acp_connection_for_restore_prompt_and_close() {
    let fixture = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let target = fixture.record_session("saved-session").await;
    let board: message_board::SessionRef =
        collaboration_protocol::ProviderIdentity::session_to_board(&target)
            .expect("board identity");
    let hub = Arc::new(ProviderSessionEventHub::new(
        fixture.clock.clone(),
        crate::provider_test_support::registration_scope(fixture.store.clone()),
    ));
    let wire_receipt = fixture.path.with_file_name("owner-wire.json");
    let runtime = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
        launch_fixture_agent(
            "permission-mode-agent.ts",
            vec![
                wire_receipt.display().to_string(),
                "cursor".into(),
                "no-directories".into(),
                "advertise-restore".into(),
                "plain-prompts".into(),
                "advertise-close".into(),
            ],
        ),
        acp_client_runtime::ProviderModelPicker::Standard,
        vec![acp_client_runtime::McpHttpServer::new(
            "fixture",
            "http://127.0.0.1:1/mcp",
        )],
        hub.clone(),
        board.endpoint.clone(),
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        fixture.clock.clone(),
    )
    .await
    .expect("actual ACP connection");
    let door = runtime.session_owner_door(fixture.store.clone(), hub.clone());
    let owner = door
        .open(
            target.clone(),
            crate::provider_session_setup::session_work_roots::ProviderWorkRoots::default(),
        )
        .expect("open owner");
    let load = operation(&fixture, &target, ProviderOperationKind::ConversationLoad).await;
    let loaded = owner
        .restore(load, RestoreVia::Load)
        .await
        .expect("owner restore reply");
    assert!(loaded.saved);
    assert!(
        matches!(loaded.reply, SessionOwnerReply::RestoreFinished(result)
        if matches!(result.disposition, RestoreDisposition::Restored { .. }))
    );
    let mut snapshots = owner.snapshots();
    let SessionLifecycle::Live { generation } = snapshots.borrow().lifecycle else {
        panic!("successful restore commits a live run")
    };

    let operation_id =
        operation(&fixture, &target, ProviderOperationKind::ConversationPrompt).await;
    let input = OwnerInput {
        generation,
        operation: operation_id,
        input: InputId::generate(),
        turn: TurnId(Uuid::now_v7()),
    };
    let content = PreparedPrompt::plain(vec![
        PromptContent::text("Owner route".to_owned()).expect("prompt content"),
    ]);
    let sent = owner
        .submit_input(input.clone(), content, PromptAdmission::Direct)
        .await
        .expect("owner prompt reply");
    assert!(sent.saved);
    assert!(
        matches!(sent.reply, SessionOwnerReply::PromptCompleted { input: sent, .. } if sent == input)
    );

    let close = operation(&fixture, &target, ProviderOperationKind::ConversationClose).await;
    let closed = owner
        .settle(
            close,
            SessionOwnerCommand::Close {
                generation,
                attempt: CloseAttempt(close),
            },
        )
        .await
        .expect("owner close reply");
    assert!(matches!(
        closed.reply,
        SessionOwnerReply::CloseFinished {
            outcome: CloseOutcome::Confirmed,
            ..
        }
    ));
    snapshots
        .wait_for(|snapshot| snapshot.projection.state == SessionState::Unloaded)
        .await
        .expect("confirmed run release");
    while !owner.publications_settled_for_test() {
        tokio::task::yield_now().await;
    }
    assert_eq!(owner.save_status_for_test().lost, 0);
    assert_eq!(
        hub.live_state(&board).await.expect("hub projection"),
        SessionState::Unloaded
    );
    let recorded: serde_json::Value =
        serde_json::from_slice(&std::fs::read(wire_receipt).expect("wire receipt"))
            .expect("recorded wire");
    assert_eq!(recorded["restores"].as_array().map(Vec::len), Some(1));
    assert_eq!(recorded["prompts"].as_array().map(Vec::len), Some(1));
    assert_eq!(recorded["closes"].as_array().map(Vec::len), Some(1));

    door.shutdown().await;
    runtime.shutdown().await;
}

struct SnapshotRecorder(
    tokio::sync::mpsc::UnboundedSender<(u64, SessionSnapshot, SessionSnapshot)>,
);

impl SessionOwnerSnapshotObserver for SnapshotRecorder {
    fn observe(
        &self,
        _session: &str,
        sequence: u64,
        previous: &SessionSnapshot,
        current: &SessionSnapshot,
    ) {
        self.0
            .send((sequence, previous.clone(), current.clone()))
            .expect("recorder open");
    }
}

fn live_snapshot() -> SessionSnapshot {
    use provider_session_machines::session_owner::{
        OwnerAddress, OwnerIncarnation, SessionOwnerMachine,
    };
    let address = OwnerAddress {
        incarnation: OwnerIncarnation(Uuid::from_u128(0x7000800000000001)),
        connection_epoch: ConnectionEpoch(Uuid::from_u128(0x7000800000000002)),
    };
    let mut snapshot = SessionOwnerMachine::new(address).snapshot();
    snapshot.lifecycle = SessionLifecycle::Live {
        generation: provider_session_machines::SessionGeneration::from_number(1),
    };
    snapshot
}

#[test]
fn observer_drains_ready_snapshot_before_shutdown() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("runtime");
    runtime.block_on(async {
        for _ in 0..64 {
            let live = live_snapshot();
            let (sender, receiver) = watch::channel(live.clone());
            let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
            let observers = Arc::new(Mutex::new(vec![(
                1,
                Arc::new(SnapshotRecorder(events)) as Arc<dyn SessionOwnerSnapshotObserver>,
            )]));
            let (_installed, installed_rx) = watch::channel(1);
            let stopped = CancellationToken::new();
            let task = tokio::spawn(observe_snapshots(
                "session".into(),
                1,
                receiver,
                observers,
                installed_rx,
                stopped.clone(),
                CancellationToken::new(),
            ));
            received.recv().await.expect("initial replay");
            let mut unloaded = live.clone();
            unloaded.lifecycle = SessionLifecycle::NotLoaded {
                last: provider_session_machines::SessionGeneration::from_number(1),
            };
            unloaded.settings_block_input = true;
            sender.send_replace(unloaded.clone());
            stopped.cancel();
            task.await.expect("observer task");
            let (_, previous, current) = received.recv().await.expect("unload delivered");
            assert_eq!(previous, live);
            assert_eq!(current, unloaded);
            assert!(received.try_recv().is_err());
        }
    });
}

#[tokio::test]
async fn observer_flushes_live_snapshot_on_shutdown() {
    let fixture = LiveDoorFixture::start(None).await;
    let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
    fixture
        .door
        .install_snapshot_observer(Arc::new(SnapshotRecorder(events)));
    let (sequence, _, live) = next_live(&mut received).await;
    // Keep a live watch open even if the real ACP owner closes its sender first.
    let (keep_open, rx) = watch::channel(live.clone());
    let (sent, mut probe) = tokio::sync::mpsc::unbounded_channel();
    let observers: SnapshotObservers =
        Arc::new(Mutex::new(vec![(1, Arc::new(SnapshotRecorder(sent)))]));
    fixture.door.spawn_observer_for_test(observe_snapshots(
        "held".into(),
        sequence,
        rx,
        observers,
        fixture.door.observer_updates_for_test(),
        fixture.door.shutdown_token_for_test(),
        CancellationToken::new(),
    ));
    next_live(&mut probe).await;
    fixture.door.shutdown().await;
    assert!(
        take_unload(&mut probe).is_some(),
        "shutdown must flush a still-open live watch"
    );
    drop(keep_open);
    let (exit_sequence, previous, _) =
        take_unload(&mut received).expect("flush precedes shutdown return");
    assert_eq!(exit_sequence, sequence);
    assert_eq!(previous.owner, live.owner);
    fixture.runtime.shutdown().await;
}

#[tokio::test]
async fn observer_flushes_stopped_incarnation_sequence() {
    let fixture = LiveDoorFixture::start(Some("session/load")).await;
    let warm = fixture.attach_warm();
    let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
    fixture
        .door
        .install_snapshot_observer(Arc::new(SnapshotRecorder(events)));
    let (sequence, _, live) = next_live(&mut received).await;
    let roots = crate::provider_session_setup::session_work_roots::ProviderWorkRoots::default();
    assert_model(&warm, "first");
    let (task, ports, successor) = fixture
        .door
        .recover_session(&fixture.target, &fixture.owner, roots.clone())
        .expect("registry replacement");
    fixture.door.run_registered(
        fixture.target.clone(),
        task,
        ports,
        successor.clone(),
        roots,
    );
    let load = operation(
        &fixture.store,
        &fixture.target,
        ProviderOperationKind::ConversationLoad,
    )
    .await;
    successor
        .restore(load, RestoreVia::Load)
        .await
        .expect("restore successor");
    let mut flushed = false;
    let (new_sequence, new_live) = loop {
        let (seq, before, after) = received.recv().await.expect("owner sequence");
        if seq == sequence
            && matches!(before.lifecycle, SessionLifecycle::Live { .. })
            && matches!(after.lifecycle, SessionLifecycle::NotLoaded { .. })
        {
            assert_eq!(before.owner, live.owner);
            flushed = true;
        }
        if seq > sequence && matches!(after.lifecycle, SessionLifecycle::Live { .. }) {
            break (seq, after);
        }
    };
    assert_model(&warm, "second");
    assert!(new_sequence > sequence);
    assert_ne!(new_live.owner, live.owner);
    fixture.door.shutdown().await;
    assert!(
        flushed
            || std::iter::from_fn(|| received.try_recv().ok())
                .any(|(seq, _, event)| seq == sequence
                    && matches!(event.lifecycle, SessionLifecycle::NotLoaded { .. })),
        "old incarnation must flush"
    );
    warm.shutdown().await;
    fixture.runtime.shutdown().await;
}

#[tokio::test]
async fn late_observer_replays_without_duplicate_turn_and_keeps_primary() {
    let fixture = LiveDoorFixture::start(Some("session/prompt")).await;
    let (primary_events, mut primary) = tokio::sync::mpsc::unbounded_channel();
    let (secondary_events, mut secondary) = tokio::sync::mpsc::unbounded_channel();
    fixture
        .door
        .install_snapshot_observer(Arc::new(SnapshotRecorder(primary_events)));
    next_live(&mut primary).await;
    let generation = match fixture.owner.snapshots().borrow().lifecycle {
        SessionLifecycle::Live { generation } => generation,
        _ => panic!("live"),
    };
    let operation_id = operation(
        &fixture.store,
        &fixture.target,
        ProviderOperationKind::ConversationPrompt,
    )
    .await;
    let input = OwnerInput {
        generation,
        operation: operation_id,
        input: InputId::generate(),
        turn: TurnId(Uuid::now_v7()),
    };
    let content = PreparedPrompt::plain(vec![
        PromptContent::text("test".to_owned()).expect("prompt"),
    ]);
    fixture
        .owner
        .submit_input(input, content, PromptAdmission::Direct)
        .await
        .expect("prompt");
    loop {
        let (_, _, snapshot) = primary.recv().await.expect("prompt event");
        if snapshot.last_live_turn.is_some() {
            break;
        }
    }
    let checkpoint = fixture.store.clock.wait_checkpoint();
    let warm = fixture.attach_warm();
    fixture
        .door
        .install_snapshot_observer(Arc::new(SnapshotRecorder(secondary_events)));
    let (_, before, after) = secondary.recv().await.expect("secondary replay");
    assert!(after.last_live_turn.is_some());
    assert_eq!(before.last_live_turn, after.last_live_turn);
    assert_model(&warm, "first");
    let deadline = fixture
        .store
        .clock
        .monotonic_now()
        .after(std::time::Duration::from_secs(25 * 60));
    assert!(
        fixture
            .store
            .clock
            .wait_registrations_since(checkpoint)
            .iter()
            .all(|wait| wait.deadline != deadline)
    );
    fixture.door.shutdown().await;
    assert!(
        take_unload(&mut primary).is_some(),
        "primary still receives exit"
    );
    assert!(
        take_unload(&mut secondary).is_some(),
        "secondary receives exit"
    );
    fixture.runtime.shutdown().await;
}

type SnapshotEvents = tokio::sync::mpsc::UnboundedReceiver<(u64, SessionSnapshot, SessionSnapshot)>;

fn take_unload(events: &mut SnapshotEvents) -> Option<(u64, SessionSnapshot, SessionSnapshot)> {
    while let Ok(event) = events.try_recv() {
        if matches!(event.1.lifecycle, SessionLifecycle::Live { .. })
            && matches!(event.2.lifecycle, SessionLifecycle::NotLoaded { .. })
        {
            return Some(event);
        }
    }
    None
}

async fn next_live(events: &mut SnapshotEvents) -> (u64, SessionSnapshot, SessionSnapshot) {
    loop {
        let event = events.recv().await.expect("observer event");
        if matches!(event.2.lifecycle, SessionLifecycle::Live { .. }) {
            return event;
        }
    }
}

struct LiveDoorFixture {
    store: StoreFixture<router_clock::ManualClock>,
    target: SessionRef,
    runtime: ExternalProviderRuntime,
    door: Arc<SessionOwnerDoor>,
    owner: Arc<SessionOwnerAddress>,
}

fn assert_model(warm: &crate::provider_cache_warm::ProviderCacheWarm, expected: &str) {
    let model = warm
        .model_ledger()
        .model_for_local_session("observer-session");
    assert_eq!(
        model.as_ref().map(|m| m.0.as_str()),
        Some(expected),
        "observer model replay"
    );
}

struct RejectWarm;
impl crate::provider_cache_warm::WarmPromptSubmitter for RejectWarm {
    fn submit_warm_prompt(
        &self,
        _: SessionRef,
        _: crate::provider_cache_warm::WarmRun,
        _previous_pings: u32,
        _: InputId,
        _: CancellationToken,
        _: collaboration_runtime::provider_cache_warm::WarmModelFence,
    ) -> collaboration_runtime::provider_cache_warm::WarmPromptFuture<'_> {
        panic!("late replay must not submit a warm prompt")
    }
}

impl LiveDoorFixture {
    fn attach_warm(&self) -> Arc<crate::provider_cache_warm::ProviderCacheWarm> {
        let warm = crate::provider_cache_warm::ProviderCacheWarm::for_provider(
            collaboration_protocol::ProviderKind::Antigravity,
            Some(crate::CacheWarmSetting {
                enabled: true,
                ..crate::CacheWarmSetting::ANTIGRAVITY_DEFAULT
            }),
            self.target.endpoint.clone(),
            self.store.clock.clone(),
            Arc::new(RejectWarm),
            Arc::default(),
        )
        .unwrap();
        self.door.install_snapshot_observer(warm.clone());
        warm
    }
    async fn start(follow_up: Option<&str>) -> Self {
        let store = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
            chrono::DateTime::UNIX_EPOCH,
        )))
        .await;
        let target = store.record_session("observer-session").await;
        let board =
            collaboration_protocol::ProviderIdentity::session_to_board(&target).expect("board");
        let hub = Arc::new(ProviderSessionEventHub::new(
            store.clock.clone(),
            crate::provider_test_support::registration_scope(store.store.clone()),
        ));
        use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;
        use serde_json::json;
        let model = |value: &str| json!({"configOptions":[{"id":"model","name":"Model","category":"model","type":"select","currentValue":value,"options":[{"value":"first","name":"First"},{"value":"second","name":"Second"}]}]});
        let script=AcpFixtureScript::new()
            .expect_request("init","initialize",json!({}))
            .respond("init",json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true},"agentInfo":{"name":"observer","version":"1"}}))
            .expect_request("load","session/load",json!({}))
            .respond("load",model("first"));
        let script = if let Some(method) = follow_up {
            let reply = if method == "session/load" {
                model("second")
            } else {
                json!({"stopReason":"end_turn"})
            };
            script
                .expect_request("follow", method, json!({}))
                .respond("follow", reply)
        } else {
            script
        };
        let runtime = ExternalProviderRuntime::initialize_with_mcp_http_and_hub(
            script.launch(),
            acp_client_runtime::ProviderModelPicker::Standard,
            vec![],
            hub.clone(),
            board.endpoint,
            Arc::new(acp_provider_adapters::StandardAcpBehavior),
            store.clock.clone(),
        )
        .await
        .expect("fixture ACP");
        let door = runtime.session_owner_door(store.store.clone(), hub);
        let owner = door
            .open(
                target.clone(),
                crate::provider_session_setup::session_work_roots::ProviderWorkRoots::default(),
            )
            .expect("owner");
        let load = operation(&store, &target, ProviderOperationKind::ConversationLoad).await;
        owner
            .restore(load, RestoreVia::Load)
            .await
            .expect("restore");
        Self {
            store,
            target,
            runtime,
            door,
            owner,
        }
    }
}

#[test]
fn replay_separates_active_foreground_from_historical_turns() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    hegel::Hegel::new(|case| {
        let foreground = case.draw(hegel::generators::booleans());
        let generation = provider_session_machines::SessionGeneration::from_number(
            case.draw(hegel::generators::integers::<u64>().min_value(1)),
        );
        let mut live = live_snapshot();
        live.lifecycle = SessionLifecycle::Live { generation };
        let operation = Uuid::now_v7();
        live.foreground = foreground.then(|| OwnerInput {
            generation,
            operation,
            turn: TurnId(operation),
            input: InputId::generate(),
        });
        let (events, mut received) = tokio::sync::mpsc::unbounded_channel();
        let observers: SnapshotObservers =
            Arc::new(Mutex::new(vec![(1, Arc::new(SnapshotRecorder(events)))]));
        let (_sender, receiver) = watch::channel(live.clone());
        let (_installed, installed_rx) = watch::channel(1);
        let stopped = CancellationToken::new();
        runtime.block_on(async {
            let task = tokio::spawn(observe_snapshots(
                "session".into(),
                1,
                receiver,
                observers,
                installed_rx,
                stopped.clone(),
                CancellationToken::new(),
            ));
            let (_, baseline, observed) = received.recv().await.expect("live replay");
            assert_eq!(observed, live);
            assert!(baseline.foreground.is_none());
            assert_eq!(baseline.recent_steer, live.recent_steer);
            assert_eq!(baseline.last_live_turn, live.last_live_turn);
            stopped.cancel();
            task.await.unwrap();
        });
    })
    .settings(hegel::Settings::new().test_cases(64).seed(Some(0xa6779)))
    .run();
}

#[tokio::test]
async fn merged_warm_snapshot_uses_completion_usage_before_arming_again() {
    use crate::provider_cache_warm::{ProviderCacheWarm, WarmPromptSubmitter, WarmRun};
    use collaboration_runtime::provider_cache_warm::{WarmModelFence, WarmPromptFuture};
    use provider_session_machines::{
        session_owner::LastLiveTurn, session_warm_machine::TurnTokenUsage,
    };
    use router_clock::ClockNow;
    use session_event_model::{StopReason, TurnOutcome};
    struct Submit(tokio::sync::mpsc::UnboundedSender<InputId>);
    impl WarmPromptSubmitter for Submit {
        fn submit_warm_prompt(
            &self,
            _: SessionRef,
            _: WarmRun,
            _: u32,
            input: InputId,
            _: CancellationToken,
            _: WarmModelFence,
        ) -> WarmPromptFuture<'_> {
            self.0.send(input).unwrap();
            Box::pin(async { Ok(()) })
        }
    }
    let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ep=serde_json::from_value(serde_json::json!({"serviceId":"019f0000-0000-7000-8000-000000000013","endpointId":"claude-local"})).unwrap();
    let warm = ProviderCacheWarm::for_provider(
        collaboration_protocol::ProviderKind::ClaudeCode,
        Some(crate::CacheWarmSetting::CLAUDE_DEFAULT),
        ep,
        clock.clone(),
        Arc::new(Submit(tx)),
        Arc::default(),
    )
    .unwrap();
    let mut previous = live_snapshot();
    let interval = std::time::Duration::from_secs(55 * 60);
    let mut input = InputId::generate();
    for cached in [None, Some(90), Some(0)] {
        let mut current = previous.clone();
        current.last_live_turn = Some(LastLiveTurn {
            operation: Uuid::now_v7(),
            generation: provider_session_machines::SessionGeneration::from_number(1),
            turn: TurnId(Uuid::now_v7()),
            input: input.clone(),
            cancel_requested: false,
            observed_at_ms: clock.utc_now().timestamp_millis(),
            outcome: TurnOutcome::Ended {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
            },
            turn_usage: cached.map(|read| TurnTokenUsage {
                input_tokens: Some(10),
                cached_read_tokens: Some(read),
                ..Default::default()
            }),
        });
        let before = clock.wait_checkpoint();
        warm.observe("snapshot", 1, &previous, &current);
        if cached == Some(0) {
            // Give a newly spawned timer a poll on this current-thread executor before checking its registration.
            let witness = clock.clone();
            let deadline = clock.monotonic_now().after(interval);
            let barrier = tokio::spawn(async move {
                tokio::task::yield_now().await;
                witness.wait_checkpoint()
            });
            assert_eq!(
                barrier.await.unwrap(),
                before,
                "merged miss armed another warm timer"
            );
            clock.advance(interval).unwrap();
            tokio::task::yield_now().await;
            assert!(
                rx.try_recv().is_err(),
                "merged miss submitted an extra ping"
            );
            assert!(
                !clock
                    .wait_registrations_since(before)
                    .iter()
                    .any(|wait| wait.deadline == deadline),
                "merged miss scheduled an extra ping"
            );
        } else {
            clock
                .not_due_check_now(clock.monotonic_now().after(interval))
                .await;
            clock.advance(interval).unwrap();
            input = rx.recv().await.unwrap();
        }
        previous = current;
    }
    warm.shutdown().await;
    assert!(rx.try_recv().is_err());
}
