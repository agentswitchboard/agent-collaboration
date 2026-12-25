use super::*;

async fn restore_window_permission(
    agent: &ScriptedLineAgent,
    id: &str,
    session: &str,
    path: &Path,
) -> Value {
    agent
        .request_callback(
            id,
            "session/request_permission",
            json!({
                "sessionId": session,
                "toolCall": {
                    "toolCallId": id, "title":"In-folder edit", "kind":"edit",
                    "locations":[{"path":path}],
                },
                "options":[
                    {"optionId":"allow","name":"Allow","kind":"allow_once"},
                    {"optionId":"reject","name":"Reject","kind":"reject_once"},
                ],
            }),
        )
        .await
}

fn restore_item_order(observations: &RestoreObservations) -> Vec<String> {
    observations
        .events
        .lock()
        .expect("restore observations")
        .iter()
        .filter_map(|event| match event {
            SessionEvent::ItemStarted { item } => Some(item.item_id.clone()),
            _ => None,
        })
        .collect()
}

async fn wait_for_restore_item(observations: &RestoreObservations, item_id: &str) {
    loop {
        let changed = observations.events_changed.notified();
        if restore_item_order(observations)
            .iter()
            .any(|seen| seen == item_id)
        {
            return;
        }
        changed.await;
    }
}

#[tokio::test]
async fn load_replay_live_events_and_requests_across_all_three_windows_never_grant_before_activate()
{
    let observations = Arc::new(RestoreObservations::default());
    let clock = restore_clock();
    let approvals =
        Arc::new(crate::acp_owner_fixture::create_settings_order::ApprovalPort::counting());
    let (client_end, agent_end) = tokio::io::duplex(64 * 1024);
    let (agent, task) = ScriptedLineAgent::start(agent_end);
    let client = Arc::new(
        AgentSessionClient::initialize_in_process(
            client_end,
            task,
            approvals.clone(),
            observations.clone(),
            Arc::new(acp_client_runtime::test_behavior::ClaudeLikeAutoBehavior),
            clock,
        )
        .await
        .expect("initialize"),
    );
    let session = client
        .create_session(PathBuf::from("/scenario"))
        .await
        .expect("create");
    client.close_session(session.clone()).await.expect("close");
    client
        .restore(
            session.clone(),
            PathBuf::from("/scenario"),
            SessionRestoreSetup::default(),
            RestoreVia::Resume,
        )
        .await
        .expect("previous run");
    agent.announce_replay_tool(&session, "retired-tool").await;
    wait_for_restore_item(&observations, "retired-tool").await;
    client
        .close_session(session.clone())
        .await
        .expect("retire the earlier run");
    observations
        .events
        .lock()
        .expect("restore observations")
        .clear();

    let cwd = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let target_file = cwd.join("Cargo.toml");
    agent.restore_in_mode("plan");
    agent.hold_next_restore_answer();
    agent.hold_setting_answers();
    let loading = tokio::spawn({
        let client = client.clone();
        let session = session.clone();
        async move {
            client
                .restore(
                    session,
                    cwd.clone(),
                    SessionRestoreSetup {
                        requested_mode: Some("auto".to_owned()),
                        scratch_folder: Some(cwd),
                        work_roots: SessionWorkRoots {
                            router_auto: true,
                            ..SessionWorkRoots::default()
                        },
                    },
                    RestoreVia::Load,
                )
                .await
        }
    });
    agent.received("session/load").await;
    agent
        .announce_replay_tool(&session, "history-before-load-answer")
        .await;
    let before_reply =
        restore_window_permission(&agent, "before-load-reply", &session, &target_file).await;
    assert_eq!(
        before_reply.get("result"),
        Some(&json!({"outcome":{"outcome":"cancelled"}}))
    );
    assert_eq!(approvals.asked(), 0);
    assert!(restore_item_order(&observations).is_empty());

    agent.release_load_answers();
    // The mode request proves the owner consumed the load reply and captured
    // replay. Holding its answer keeps the wire-ready run from activation.
    agent.mode_sets_received(1).await;
    assert_eq!(agent.mode_sets(), ["auto"]);
    agent
        .announce_replay_tool(&session, "live-before-activation")
        .await;
    let before_activate =
        restore_window_permission(&agent, "before-activate", &session, &target_file).await;
    assert_eq!(
        before_activate.get("result"),
        Some(&json!({"outcome":{"outcome":"cancelled"}}))
    );
    assert_eq!(approvals.asked(), 0);
    assert!(
        restore_item_order(&observations).is_empty(),
        "history and live events await activation"
    );

    agent.release_setting_answers();
    let restored = loading
        .await
        .expect("load task")
        .expect("activation with accepted settings");
    assert_eq!(observed_mode(&restored), Some("auto"));
    agent.hold_next_prompt();
    let prompt = async {
        let input =
            ProviderTurnInput::Prompt(session_event_model::ProviderSubmission::plain(vec![
                session_event_model::PromptContent::text("continue once".to_owned())
                    .expect("prompt text"),
            ]));
        client
            .submit_with_approval_dispatch_for_input(
                session.clone(),
                session_event_model::InputId::generate(),
                input,
                (),
                None,
            )
            .await
            .expect("restored input completes");
    };
    tokio::pin!(prompt);
    tokio::select! {
        () = agent.wait_for_held_prompt() => {},
        () = &mut prompt => panic!("the first live prompt completed before the permission witness"),
    }
    agent
        .update_tool(&session, "retired-tool", "retired run must not publish")
        .await;
    agent
        .announce_replay_tool(&session, "live-after-activation")
        .await;
    wait_for_restore_item(&observations, "live-after-activation").await;
    agent
        .update_tool(&session, "live-after-activation", "live update")
        .await;
    let after_activate =
        restore_window_permission(&agent, "after-activate", &session, &target_file).await;
    assert_eq!(
        after_activate.get("result"),
        Some(&json!({"outcome":{"outcome":"selected","optionId":"allow"}}))
    );
    assert_eq!(approvals.asked(), 1);
    agent.release_held_prompt().await;
    prompt.await;

    assert!(observations.events.lock().expect("restore observations").iter().any(|event| {
        matches!(event, SessionEvent::ItemUpdated { item } if item.item_id == "live-after-activation")
    }), "a current tool update must reach the sink");
    let item_order = restore_item_order(&observations);
    let scenario_tools = item_order
        .iter()
        .filter(|id| {
            [
                "history-before-load-answer",
                "live-before-activation",
                "live-after-activation",
                "retired-tool",
            ]
            .contains(&id.as_str())
        })
        .map(String::as_str)
        .collect::<Vec<_>>();
    assert_eq!(
        scenario_tools,
        [
            "history-before-load-answer",
            "live-before-activation",
            "live-after-activation"
        ]
    );
    assert!(
        observations
            .events
            .lock()
            .expect("restore observations")
            .iter()
            .all(|event| match event {
                SessionEvent::ItemStarted { item } | SessionEvent::ItemUpdated { item } => {
                    item.item_id != "retired-tool"
                }
                SessionEvent::ItemCompleted { item_id } => item_id != "retired-tool",
                _ => true,
            }),
        "a tool event belonging to the retired run was forwarded"
    );
    client.shutdown().await;
}

#[tokio::test]
async fn bounded_live_event_port_overflow_during_load_never_blocks_controller() {
    let address = OwnerAddress {
        incarnation: OwnerIncarnation(Uuid::now_v7()),
        connection_epoch: ConnectionEpoch(Uuid::now_v7()),
    };
    // Only stream events are limited. Two events fill the stream; exact replies need no slot.
    let command_limit = NonZeroUsize::new(4).expect("command limit");
    let event_limit = NonZeroUsize::new(2).expect("event limit");
    let (task, handle) =
        SessionOwnerTask::new(address, restore_clock(), command_limit, event_limit);
    let retired = CancellationToken::new();
    let stop = CancellationToken::new();
    let (route_preparing, preparing) = oneshot::channel();
    let (restore_finished, restored) = oneshot::channel();
    let owner = task.run(
        RoutePreparationPorts {
            route_preparing: Some(route_preparing),
            restore_finished: Some(restore_finished),
        },
        stop.clone(),
    );
    tokio::pin!(owner);
    let attempt = LoadAttempt(Uuid::now_v7());
    let admitted = handle
        .try_submit(
            address,
            SessionOwnerCommand::Restore {
                attempt,
                via: RestoreVia::Load,
            },
        )
        .expect("restore enters the command port");
    assert_eq!(
        owner.as_mut().now_or_never(),
        None,
        "owner awaits route readiness"
    );
    let run = preparing
        .now_or_never()
        .expect("owner reached route preparation")
        .expect("route preparation receipt");
    admitted
        .now_or_never()
        .expect("owner responded to the restore command")
        .expect("restore command receipt")
        .expect("restore admitted");
    assert!(
        matches!(handle.snapshots().borrow().lifecycle, SessionLifecycle::Loading { generation, .. } if generation == run.generation)
    );

    let port = handle.completion_port();
    let observation = || OwnerEvent::Stream {
        run: run.generation,
        expected_turn: None,
        event: SessionEvent::CapabilitiesChanged {
            capabilities: Default::default(),
        },
    };
    for _ in 0..2 {
        assert_eq!(
            port.send_lifecycle_observation(address, observation(), &retired)
                .now_or_never(),
            Some(Ok(()))
        );
    }
    let overflow = port.send_lifecycle_observation(address, observation(), &retired);
    tokio::pin!(overflow);
    assert_eq!(
        overflow.as_mut().now_or_never(),
        None,
        "the actual stream credit is exhausted"
    );
    port.reserve(address)
        .expect("the saturated stream must leave room for route readiness")
        .send(OwnerEvent::Prepare(RestorePreparation::RouteReady(run)));

    assert_eq!(
        owner.as_mut().now_or_never(),
        None,
        "owner remains running after draining events"
    );
    let result = restored
        .now_or_never()
        .expect("load settles while a backed-up stream producer yields")
        .expect("restore caller receives the outcome");
    assert_eq!(result.attempt, run);
    assert!(matches!(
        result.disposition,
        RestoreDisposition::Restored { .. }
    ));
    assert!(
        matches!(handle.snapshots().borrow().lifecycle, SessionLifecycle::Live { generation } if generation == run.generation)
    );
    retired.cancel();
    assert_eq!(overflow.now_or_never(), Some(Err(EventRefusal::Retired)));
    stop.cancel();
    assert_eq!(owner.now_or_never(), Some(Ok(())));
}
