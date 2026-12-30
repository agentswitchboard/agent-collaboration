#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Contract asserts; setup may fail."
)]
async fn resync_reattaches_and_forwards_the_next_turn() -> Result<(), Box<dyn std::error::Error>> {
    use tokio::time::{Duration, timeout};

    let directory = tempfile::Builder::new().prefix("sock-").tempdir_in("/tmp")?;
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
        crate::router_session_app_server::serve_test_app_server_connection(stream, context)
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
