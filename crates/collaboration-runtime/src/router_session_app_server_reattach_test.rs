use super::test_support::ScriptedSessionBackend;
use super::*;
use session_event_model::SessionEvent;
use std::{os::unix::fs::PermissionsExt, sync::Arc};
use tokio::net::UnixListener;
use tokio_tungstenite::client_async;

/// A missed terminal event must settle the TUI after broadcast lag.
#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Contract asserts; setup may fail."
)]
async fn lag_replays_missed_item_and_turn_completion() -> Result<(), Box<dyn std::error::Error>> {
    use session_event_model::{InputId, SessionItem, SessionItemKind, StopReason, TurnOutcome};
    use tokio::time::{Duration, timeout};

    let directory = tempfile::tempdir()?;
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))?;
    let listener = UnixListener::bind(directory.path().join("claude.sock"))?;
    let backend = ScriptedSessionBackend::new()?;
    handle_app_server_thread_request(
        "thread/start",
        json!({"cwd":directory.path()}),
        Arc::clone(&backend) as Arc<dyn SessionCommandPort>,
        Arc::clone(&backend) as Arc<dyn SessionEventHub>,
        backend.endpoint.clone(),
        ScriptedSessionBackend::actor()?,
        &[],
    )
    .await?;
    let item = SessionItem {
        item_id: "answer".into(),
        kind: SessionItemKind::AgentMessage,
        text: Some("done".into()),
    };
    *backend.history.lock().expect("test lock") = vec![
        HubEvent {
            sequence: 1,
            event: SessionEvent::TurnStarted {
                turn_id: "turn-1".into(),
                input_id: InputId::generate(),
            },
        },
        HubEvent {
            sequence: 2,
            event: SessionEvent::ItemStarted { item: item.clone() },
        },
    ];
    let context = Arc::new(RouterSessionAppServerContext::new(
        backend.endpoint.clone(),
        ScriptedSessionBackend::actor()?,
        Arc::clone(&backend) as Arc<dyn SessionCommandPort>,
        Arc::clone(&backend) as Arc<dyn SessionEventHub>,
        super::test_support::model_catalog(tokio::sync::watch::channel(Vec::new()).1),
    ));
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept client");
        serve_router_session_app_server_connection(stream, context)
            .await
            .expect("serve client");
    });
    let stream = UnixStream::connect(directory.path().join("claude.sock")).await?;
    let (mut client, _) = client_async("ws://localhost/rpc", stream).await?;
    client
        .send(Message::Text(
            json!({"id":1,"method":"thread/resume","params":{
                "threadId":backend.session.session_id.as_str()
            }})
            .to_string()
            .into(),
        ))
        .await?;
    let reply: Value = serde_json::from_str(
        timeout(
            Duration::from_secs(2),
            super::test_support::next_non_skill_frame(&mut client),
        )
        .await?
        .ok_or("resume reply")??
        .to_text()?,
    )?;
    assert_eq!(reply["id"], 1);
    timeout(
        Duration::from_secs(2),
        backend.attachment_created.notified(),
    )
    .await?;
    backend.history.lock().expect("test lock").extend([
        HubEvent {
            sequence: 3,
            event: SessionEvent::ItemCompleted {
                item_id: "answer".into(),
            },
        },
        HubEvent {
            sequence: 4,
            event: SessionEvent::TurnEnded {
                turn_id: "turn-1".into(),
                outcome: TurnOutcome::Ended {
                    stop_reason: StopReason::EndTurn,
                    local_cause: None,
                },
            },
        },
    ]);
    // The receiver holds 16 events. Publishing 18 without yielding forces a
    // Lagged result while the completed Turn exists only in the new snapshot.
    for sequence in 5..=22 {
        backend.events.send(HubEvent {
            sequence,
            event: SessionEvent::StateChanged {
                state: session_event_model::SessionState::Idle,
            },
        })?;
    }
    let completed_item: Value = serde_json::from_str(
        timeout(
            Duration::from_secs(2),
            super::test_support::next_non_skill_frame(&mut client),
        )
        .await?
        .ok_or("item completion")??
        .to_text()?,
    )?;
    let completed_turn: Value = serde_json::from_str(
        timeout(
            Duration::from_secs(2),
            super::test_support::next_non_skill_frame(&mut client),
        )
        .await?
        .ok_or("turn completion")??
        .to_text()?,
    )?;
    assert_eq!(completed_item["method"], "item/completed");
    assert_eq!(completed_turn["method"], "turn/completed");
    assert_eq!(completed_turn["params"]["turn"]["status"], "completed");
    assert_eq!(
        backend
            .attachment_count
            .load(std::sync::atomic::Ordering::Relaxed),
        2
    );
    client.close(None).await?;
    server.await?;
    Ok(())
}

struct ObservedConcreteHub {
    inner: Arc<switchboard_session_events::ProviderSessionEventHub>,
    attachment_count: std::sync::atomic::AtomicUsize,
    attachment_created: tokio::sync::Notify,
}

impl SessionEventHub for ObservedConcreteHub {
    fn skill_view(
        &self,
        session: SessionRef,
        cwd: std::path::PathBuf,
    ) -> collaboration_contracts::HubFuture<'_, collaboration_contracts::SkillViewAttachment> {
        self.inner.skill_view(session, cwd)
    }
    fn attach(
        &self,
        session: SessionRef,
    ) -> collaboration_contracts::HubFuture<'_, SessionEventAttachment> {
        Box::pin(async move {
            let attachment = self.inner.attach(session).await?;
            self.attachment_count
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.attachment_created.notify_one();
            Ok(attachment)
        })
    }

    fn state(
        &self,
        session: SessionRef,
    ) -> collaboration_contracts::HubFuture<'_, session_event_model::SessionState> {
        self.inner.state(session)
    }

    fn sessions(
        &self,
        endpoint: SessionEndpointRef,
    ) -> collaboration_contracts::HubFuture<'_, Vec<HubSessionSummary>> {
        self.inner.sessions(endpoint)
    }
}

/// A concrete Hub epoch reset closes the old broadcast stream. The same
/// app-server socket must attach to the new epoch and forward the next Turn.
#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Contract asserts; setup may fail."
)]
async fn concrete_hub_epoch_resync_reattaches_same_tui_socket()
-> Result<(), Box<dyn std::error::Error>> {
    use collaboration_protocol::{ProviderRequestedPolicy, ProviderWorkingDirectory, RouterAccess};
    use std::num::NonZeroUsize;
    use switchboard_session_events::owner_inbox::{
        HubHistoryAvailability, HubPublication, HubPublicationBaseline, HubPublicationFact,
        HubPublicationStamp,
    };
    use tokio::{
        sync::Mutex,
        time::{Duration, timeout},
    };

    let directory = tempfile::tempdir()?;
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))?;
    let socket_path = directory.path().join("claude.sock");
    let listener = UnixListener::bind(&socket_path)?;
    let backend = ScriptedSessionBackend::new()?;
    let stored_target: collaboration_protocol::SessionRef =
        serde_json::from_value(serde_json::to_value(&backend.session)?)?;
    let owner: collaboration_protocol::ProviderIdentity =
        serde_json::from_value(json!({"humanId":"owner"}))?;
    let mut store = switchboard_session_store::ProviderOperationStore::open(
        &directory.path().join("operations.sqlite"),
    )
    .await?;
    store
        .record_session(&switchboard_session_store::ProviderSessionRecord {
            target: stored_target,
            working_directory: ProviderWorkingDirectory::try_from(
                directory.path().display().to_string(),
            )?,
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: owner.clone(),
            approver: owner,
            updated_at_ms: 1,
            resume: Default::default(),
        })
        .await?;
    let hub = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
        Arc::new(Mutex::new(store)),
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
    ));
    let incarnation = uuid::Uuid::now_v7();
    let (inbox, publication) = hub.owner_inbox(backend.session.clone(), NonZeroUsize::MIN);
    inbox.install_incarnation(None, incarnation)?;
    let stop_publication = tokio_util::sync::CancellationToken::new();
    let publisher = tokio::spawn(
        publication
            .expect("start the owner publication task")
            .run(stop_publication.clone()),
    );
    inbox
        .try_offer(HubPublication::Rebase {
            stamp: HubPublicationStamp {
                incarnation,
                sequence: 1,
            },
            baseline: Box::new(HubPublicationBaseline {
                state: session_event_model::SessionState::Idle,
                turn_running: false,
                active_turn_id: None,
                capabilities: None,
                settings: None,
                skills: session_event_model::SkillView::Unknown,
                history: HubHistoryAvailability::Available,
            }),
        })?
        .await??;
    let observed = Arc::new(ObservedConcreteHub {
        inner: Arc::clone(&hub),
        attachment_count: std::sync::atomic::AtomicUsize::new(0),
        attachment_created: tokio::sync::Notify::new(),
    });
    let context = Arc::new(RouterSessionAppServerContext::new(
        backend.endpoint.clone(),
        ScriptedSessionBackend::actor()?,
        Arc::clone(&backend) as Arc<dyn SessionCommandPort>,
        Arc::clone(&observed) as Arc<dyn SessionEventHub>,
        super::test_support::model_catalog(tokio::sync::watch::channel(Vec::new()).1),
    ));
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept client");
        serve_router_session_app_server_connection(stream, context)
            .await
            .expect("serve client");
    });
    let stream = UnixStream::connect(&socket_path).await?;
    let (mut client, _) = client_async("ws://localhost/rpc", stream).await?;
    client
        .send(Message::Text(
            json!({"id":1,"method":"thread/resume","params":{
                "threadId":backend.session.session_id.as_str()
            }})
            .to_string()
            .into(),
        ))
        .await?;
    let resumed: Value = serde_json::from_str(
        super::test_support::next_non_skill_frame(&mut client)
            .await
            .ok_or("resume")??
            .to_text()?,
    )?;
    assert_eq!(resumed["id"], 1);
    observed.attachment_created.notified().await;
    inbox
        .try_offer(HubPublication::Commit {
            stamp: HubPublicationStamp {
                incarnation,
                sequence: 2,
            },
            facts: vec![HubPublicationFact::HistoryUnavailable],
            observed_at_seconds: 0,
        })?
        .await??;
    timeout(
        Duration::from_secs(2),
        observed.attachment_created.notified(),
    )
    .await?;
    hub.publish(
        backend.session.clone(),
        SessionEvent::TurnStarted {
            turn_id: "after-epoch-reset".into(),
            input_id: session_event_model::InputId::generate(),
        },
    )
    .await?;
    let started: Value = serde_json::from_str(
        timeout(
            Duration::from_secs(2),
            super::test_support::next_non_skill_frame(&mut client),
        )
        .await?
        .ok_or("turn/started")??
        .to_text()?,
    )?;
    assert_eq!(started["method"], "turn/started");
    assert_eq!(started["params"]["turn"]["id"], "after-epoch-reset");
    assert_eq!(
        observed
            .attachment_count
            .load(std::sync::atomic::Ordering::Relaxed),
        2
    );
    client.close(None).await?;
    server.await?;
    stop_publication.cancel();
    publisher.await?;
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Contract asserts; setup may fail."
)]
async fn resume_running_turn_uses_one_snapshot_and_receives_later_deltas()
-> Result<(), Box<dyn std::error::Error>> {
    use session_event_model::{SessionItem, SessionItemKind};
    use std::sync::atomic::Ordering;
    use tokio::time::{Duration, timeout};

    let directory = tempfile::tempdir()?;
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))?;
    let socket_path = directory.path().join("claude.sock");
    let listener = UnixListener::bind(&socket_path)?;
    let backend = ScriptedSessionBackend::new()?;
    handle_app_server_thread_request(
        "thread/start",
        json!({"cwd":directory.path()}),
        Arc::clone(&backend) as Arc<dyn SessionCommandPort>,
        Arc::clone(&backend) as Arc<dyn SessionEventHub>,
        backend.endpoint.clone(),
        ScriptedSessionBackend::actor()?,
        &[],
    )
    .await?;
    let thought = |text: &str| SessionItem {
        item_id: "reply".into(),
        kind: SessionItemKind::AgentMessage,
        text: Some(text.into()),
    };
    *backend.history.lock().expect("test lock") = vec![
        HubEvent {
            sequence: 1,
            event: SessionEvent::TurnStarted {
                turn_id: "turn-1".into(),
                input_id: session_event_model::InputId::generate(),
            },
        },
        HubEvent {
            sequence: 2,
            event: SessionEvent::ItemStarted {
                item: thought("first"),
            },
        },
    ];
    let context = Arc::new(RouterSessionAppServerContext::new(
        backend.endpoint.clone(),
        ScriptedSessionBackend::actor()?,
        Arc::clone(&backend) as Arc<dyn SessionCommandPort>,
        Arc::clone(&backend) as Arc<dyn SessionEventHub>,
        super::test_support::model_catalog(tokio::sync::watch::channel(Vec::new()).1),
    ));
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept client");
        serve_router_session_app_server_connection(stream, context)
            .await
            .expect("serve client");
    });
    let stream = UnixStream::connect(&socket_path).await?;
    let (mut client, _) = client_async("ws://localhost/rpc", stream).await?;
    client
        .send(Message::Text(
            json!({"id":1,"method":"thread/resume","params":{
                "threadId":backend.session.session_id.as_str()
            }})
            .to_string()
            .into(),
        ))
        .await?;
    let resumed: Value = serde_json::from_str(
        super::test_support::next_non_skill_frame(&mut client)
            .await
            .ok_or("resume")??
            .to_text()?,
    )?;
    assert_eq!(resumed["result"]["thread"]["turns"][0]["id"], "turn-1");
    assert_eq!(
        resumed["result"]["thread"]["turns"][0]["status"],
        "inProgress"
    );
    assert_eq!(backend.attachment_count.load(Ordering::Relaxed), 1);
    backend.events.send(HubEvent {
        sequence: 3,
        event: SessionEvent::ItemUpdated {
            item: thought("first second"),
        },
    })?;
    let delta: Value = serde_json::from_str(
        timeout(
            Duration::from_secs(2),
            super::test_support::next_non_skill_frame(&mut client),
        )
        .await?
        .ok_or("delta")??
        .to_text()?,
    )?;
    assert_eq!(delta["method"], "item/agentMessage/delta");
    assert_eq!(delta["params"]["delta"], " second");
    client
        .send(Message::Text(
            json!({"id":2,"method":"turn/steer","params":{
                "threadId":backend.session.session_id.as_str(),
                "expectedTurnId":"turn-1",
                "input":[{"type":"text","text":"more"}]
            }})
            .to_string()
            .into(),
        ))
        .await?;
    let steered: Value = serde_json::from_str(
        timeout(
            Duration::from_secs(2),
            super::test_support::next_non_skill_frame(&mut client),
        )
        .await?
        .ok_or("turn/steer")??
        .to_text()?,
    )?;
    assert_eq!(steered["id"], 2);
    assert_eq!(steered["result"]["turnId"], "turn-1");
    client
        .send(Message::Text(
            json!({"id":3,"method":"turn/interrupt","params":{
                "threadId":backend.session.session_id.as_str(),"turnId":"turn-1"
            }})
            .to_string()
            .into(),
        ))
        .await?;
    let first: Value = serde_json::from_str(
        timeout(
            Duration::from_secs(2),
            super::test_support::next_non_skill_frame(&mut client),
        )
        .await?
        .ok_or("interrupt frame")??
        .to_text()?,
    )?;
    let second: Value = serde_json::from_str(
        timeout(
            Duration::from_secs(2),
            super::test_support::next_non_skill_frame(&mut client),
        )
        .await?
        .ok_or("interrupt frame")??
        .to_text()?,
    )?;
    assert!([&first, &second].iter().any(|frame| frame["id"] == 3));
    assert!(
        [&first, &second]
            .iter()
            .any(|frame| frame["method"] == "turn/completed")
    );
    client.close(None).await?;
    server.await?;
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Contract asserts; setup may fail."
)]
async fn resync_reattaches_and_forwards_the_next_turn() -> Result<(), Box<dyn std::error::Error>> {
    use tokio::time::{Duration, timeout};

    let directory = tempfile::tempdir()?;
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))?;
    let socket_path = directory.path().join("claude.sock");
    let listener = UnixListener::bind(&socket_path)?;
    let backend = ScriptedSessionBackend::new()?;
    handle_app_server_thread_request(
        "thread/start",
        json!({"cwd":directory.path()}),
        Arc::clone(&backend) as Arc<dyn SessionCommandPort>,
        Arc::clone(&backend) as Arc<dyn SessionEventHub>,
        backend.endpoint.clone(),
        ScriptedSessionBackend::actor()?,
        &[],
    )
    .await?;
    let context = Arc::new(RouterSessionAppServerContext::new(
        backend.endpoint.clone(),
        ScriptedSessionBackend::actor()?,
        Arc::clone(&backend) as Arc<dyn SessionCommandPort>,
        Arc::clone(&backend) as Arc<dyn SessionEventHub>,
        super::test_support::model_catalog(tokio::sync::watch::channel(Vec::new()).1),
    ));
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept client");
        serve_router_session_app_server_connection(stream, context)
            .await
            .expect("serve client");
    });
    let stream = UnixStream::connect(&socket_path).await?;
    let (mut client, _) = client_async("ws://localhost/rpc", stream).await?;
    client
        .send(Message::Text(
            json!({"id":1,"method":"thread/resume","params":{
                "threadId":backend.session.session_id.as_str()
            }})
            .to_string()
            .into(),
        ))
        .await?;
    let resumed: Value = serde_json::from_str(
        super::test_support::next_non_skill_frame(&mut client)
            .await
            .ok_or("resume")??
            .to_text()?,
    )?;
    assert_eq!(resumed["id"], 1);
    backend.attachment_created.notified().await;
    backend.events.send(HubEvent {
        sequence: 1,
        event: SessionEvent::ResyncRequired { replay_epoch: 2 },
    })?;
    timeout(
        Duration::from_secs(2),
        backend.attachment_created.notified(),
    )
    .await?;
    backend.events.send(HubEvent {
        sequence: 2,
        event: SessionEvent::TurnStarted {
            turn_id: "after-resync".into(),
            input_id: session_event_model::InputId::generate(),
        },
    })?;
    let started: Value = serde_json::from_str(
        timeout(
            Duration::from_secs(2),
            super::test_support::next_non_skill_frame(&mut client),
        )
        .await?
        .ok_or("turn/started")??
        .to_text()?,
    )?;
    assert_eq!(started["method"], "turn/started");
    assert_eq!(started["params"]["turn"]["id"], "after-resync");
    client.close(None).await?;
    server.await?;
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Contract asserts; setup may fail."
)]
async fn turn_events_keep_flowing_while_prompt_submission_is_in_flight()
-> Result<(), Box<dyn std::error::Error>> {
    use tokio::{
        sync::Notify,
        time::{Duration, timeout},
    };

    let directory = tempfile::tempdir()?;
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))?;
    let socket_path = directory.path().join("claude.sock");
    let listener = UnixListener::bind(&socket_path)?;
    let backend = ScriptedSessionBackend::new()?;
    let gate = Arc::new(Notify::new());
    *backend.prompt_gate.lock().expect("test lock") = Some(Arc::clone(&gate));
    let context = Arc::new(RouterSessionAppServerContext::new(
        backend.endpoint.clone(),
        ScriptedSessionBackend::actor()?,
        Arc::clone(&backend) as Arc<dyn SessionCommandPort>,
        Arc::clone(&backend) as Arc<dyn SessionEventHub>,
        super::test_support::model_catalog(tokio::sync::watch::channel(Vec::new()).1),
    ));
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("accept client");
        serve_router_session_app_server_connection(stream, context)
            .await
            .expect("serve client");
    });
    let stream = UnixStream::connect(&socket_path).await?;
    let (mut client, _) = client_async("ws://localhost/rpc", stream).await?;
    client
        .send(Message::Text(
            json!({"id":1,"method":"thread/start","params":{
                "cwd":directory.path()
            }})
            .to_string()
            .into(),
        ))
        .await?;
    let started: Value = serde_json::from_str(
        super::test_support::next_non_skill_frame(&mut client)
            .await
            .ok_or("thread/start")??
            .to_text()?,
    )?;
    let thread_id = started["result"]["thread"]["id"]
        .as_str()
        .ok_or("thread id")?;
    client
        .send(Message::Text(
            json!({"id":2,"method":"turn/start","params":{
                "threadId":thread_id,"input":[{"type":"text","text":"hello"}]
            }})
            .to_string()
            .into(),
        ))
        .await?;
    backend.prompt_submitted.notified().await;
    let event: Value = serde_json::from_str(
        timeout(
            Duration::from_secs(2),
            super::test_support::next_non_skill_frame(&mut client),
        )
        .await?
        .ok_or("turn/started")??
        .to_text()?,
    )?;
    assert_eq!(event["method"], "turn/started");
    gate.notify_one();
    let reply: Value = serde_json::from_str(
        timeout(
            Duration::from_secs(2),
            super::test_support::next_non_skill_frame(&mut client),
        )
        .await?
        .ok_or("turn/start reply")??
        .to_text()?,
    )?;
    assert_eq!(reply["id"], 2);
    client.close(None).await?;
    server.await?;
    Ok(())
}
