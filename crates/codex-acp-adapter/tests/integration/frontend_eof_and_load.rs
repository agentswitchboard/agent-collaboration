use super::*;
#[tokio::test]
async fn native_callback_after_frontend_eof_fails_alone_and_finishes_actor() {
    std::fs::create_dir_all(TEST_SCRATCH).unwrap();
    std::fs::set_permissions(TEST_SCRATCH, std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket =
        std::env::temp_dir().join(format!("callback-after-eof-{}.sock", std::process::id()));
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let (turn_started_tx, turn_started_rx) = oneshot::channel();
    let (callback_tx, callback_rx) = oneshot::channel();
    let backend = tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        let mut wire = tokio_tungstenite::accept_async(stream).await?;
        for method in ["initialize", "initialized", "thread/resume"] {
            let request = read_native_request(&mut wire).await;
            assert_eq!(request["method"], method);
            if method == "initialized" {
                continue;
            }
            let result = if method == "initialize" {
                json!({})
            } else {
                json!({"cwd":"/work","model":"gpt-5.6-sol","thread":{"id":"thread-callback","cwd":"/work","status":{"type":"idle"},"turns":[]}})
            };
            reply_native(&mut wire, &request, result).await;
        }

        let activity = read_native_request(&mut wire).await;
        assert_eq!(activity["method"], "thread/read");
        reply_native(
            &mut wire,
            &activity,
            json!({"thread":{"id":"thread-callback","status":{"type":"idle"},"turns":[]}}),
        )
        .await;
        let start = read_native_request(&mut wire).await;
        assert_eq!(start["method"], "turn/start");
        reply_native(
            &mut wire,
            &start,
            json!({"turn":{"id":"turn-callback","status":"inProgress"}}),
        )
        .await;
        let _sent = turn_started_tx.send(());
        callback_rx.await.unwrap();
        wire.send(Message::Text(json!({"id":901,"method":"item/unknown/request","params":{"threadId":"thread-callback","turnId":"turn-callback"}}).to_string().into())).await?;

        let reply = read_native_request(&mut wire).await;
        assert_eq!(
            reply,
            json!({"id":901,"error":{"code":-32000,"message":"Unsupported Codex request"}})
        );
        wire.send(Message::Text(json!({"method":"turn/completed","params":{"threadId":"thread-callback","turn":{"id":"turn-callback","status":"completed"}}}).to_string().into())).await?;
        let read = read_native_request(&mut wire).await;
        assert_eq!(read["method"], "thread/read");
        assert_eq!(
            read["params"],
            json!({"threadId":"thread-callback","includeTurns":false})
        );
        reply_native(&mut wire,&read,json!({"thread":{"id":"thread-callback","model":"fixture","reasoningEffort":"medium","createdAt":1,"updatedAt":1}})).await;
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    });

    let schemas = fixture_schemas();
    let generation: collaboration_protocol::CodexGeneration = serde_json::from_value(
        json!({"serviceEpoch":"00000000-0000-4000-8000-000000000001","generation":1}),
    )
    .unwrap();
    let inputs = AcpConnectionInputs {
        scratch_scopes: std::sync::Arc::new(
            crate::recording_scratch_scopes::RecordingScratchScopes::default(),
        ),
        backend_path: socket.clone(),
        generation,
        schemas,
        stored_sessions: Arc::new(EmptyCatalog),
        holder: Arc::new(TestBindingHolder::default()),
        recorder: Arc::new(AcceptingConversationRecorder),
        retired: tokio_util::sync::CancellationToken::new(),
    };
    let (client, server) = tokio::net::UnixStream::pair().unwrap();
    let serving = tokio::spawn(serve_acp_connection(server, inputs));
    let (read, mut write) = client.into_split();
    let mut read = BufReader::new(read);
    async fn call(
        read: &mut BufReader<tokio::net::unix::OwnedReadHalf>,
        write: &mut tokio::net::unix::OwnedWriteHalf,
        id: &str,
        method: &str,
        params: Value,
    ) -> Value {
        write
            .write_all(
                format!(
                    "{}\n",
                    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut line = String::new();
        tokio::time::timeout(std::time::Duration::from_secs(3), read.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }
    let initialized = call(
        &mut read,
        &mut write,
        "initialize",
        "initialize",
        json!({"protocolVersion":1}),
    )
    .await;
    assert!(initialized.get("result").is_some());
    let loaded = call(
        &mut read,
        &mut write,
        "load",
        "session/load",
        json!({"sessionId":"thread-callback","cwd":"/work","mcpServers":[]}),
    )
    .await;
    assert!(loaded.get("result").is_some(), "load failed: {loaded}");
    write
        .write_all(format!("{}\n", json!({"jsonrpc":"2.0","id":"prompt","method":"session/prompt","params":{"sessionId":"thread-callback","prompt":[{"type":"text","text":"work"}]}})).as_bytes())
        .await
        .unwrap();
    turn_started_rx.await.unwrap();
    write.shutdown().await.unwrap();
    drop(write);
    drop(read);
    let _callback_sent = callback_tx.send(());

    serving.await.unwrap().unwrap();
    backend.await.unwrap().unwrap();
    std::fs::remove_file(socket).unwrap();
}

#[tokio::test]
async fn session_load_without_native_thread_status_fails_closed() {
    std::fs::create_dir_all(TEST_SCRATCH).unwrap();
    std::fs::set_permissions(TEST_SCRATCH, std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket = std::env::temp_dir().join(format!("missing-status-{}.sock", std::process::id()));
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let (prompt_attempted_tx, prompt_attempted_rx) = oneshot::channel();
    let backend = tokio::spawn(async move {
        let (stream, _) = listener.accept().await?;
        let mut wire = tokio_tungstenite::accept_async(stream).await?;
        for method in ["initialize", "initialized", "thread/resume"] {
            let request = read_native_request(&mut wire).await;
            assert_eq!(request["method"], method);
            if method == "initialized" {
                continue;
            }
            let result = if method == "initialize" {
                json!({})
            } else {
                // The test schema deliberately accepts this object so the
                // adapter's required-status guard is exercised directly.
                json!({"cwd":"/work","model":"gpt-5.6-sol","thread":{"id":"thread-missing-status","cwd":"/work","turns":[]}})
            };
            reply_native(&mut wire, &request, result).await;
        }
        prompt_attempted_rx.await.unwrap();
        if let Ok(Some(Ok(frame))) =
            tokio::time::timeout(std::time::Duration::from_millis(100), wire.next()).await
        {
            panic!("missing-status load dispatched native work: {frame}");
        }
        Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
    });

    let schemas = fixture_schemas();
    let generation: collaboration_protocol::CodexGeneration = serde_json::from_value(
        json!({"serviceEpoch":"00000000-0000-4000-8000-000000000001","generation":1}),
    )
    .unwrap();
    let holder = Arc::new(TestBindingHolder::default());
    let inputs = AcpConnectionInputs {
        scratch_scopes: std::sync::Arc::new(
            crate::recording_scratch_scopes::RecordingScratchScopes::default(),
        ),
        backend_path: socket.clone(),
        generation,
        schemas,
        stored_sessions: Arc::new(EmptyCatalog),
        holder,
        recorder: Arc::new(AcceptingConversationRecorder),
        retired: tokio_util::sync::CancellationToken::new(),
    };
    let (client, server) = tokio::net::UnixStream::pair().unwrap();
    let serving = tokio::spawn(serve_acp_connection(server, inputs));
    let (read, mut write) = client.into_split();
    let mut read = BufReader::new(read);
    async fn call(
        read: &mut BufReader<tokio::net::unix::OwnedReadHalf>,
        write: &mut tokio::net::unix::OwnedWriteHalf,
        id: &str,
        method: &str,
        params: Value,
    ) -> Value {
        write
            .write_all(
                format!(
                    "{}\n",
                    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut line = String::new();
        tokio::time::timeout(std::time::Duration::from_secs(3), read.read_line(&mut line))
            .await
            .unwrap()
            .unwrap();
        serde_json::from_str(&line).unwrap()
    }

    let initialized = call(
        &mut read,
        &mut write,
        "initialize",
        "initialize",
        json!({"protocolVersion":1}),
    )
    .await;
    assert!(initialized.get("result").is_some());
    let loaded = call(
        &mut read,
        &mut write,
        "load",
        "session/load",
        json!({"sessionId":"thread-missing-status","cwd":"/work","mcpServers":[]}),
    )
    .await;
    assert_eq!(loaded["error"]["code"], -32603);
    assert_eq!(loaded["error"]["data"]["kind"], "invalidThreadStatus");
    let prompt = call(
        &mut read,
        &mut write,
        "prompt",
        "session/prompt",
        json!({"sessionId":"thread-missing-status","prompt":[{"type":"text","text":"must not dispatch"}]}),
    )
    .await;
    assert_eq!(prompt["error"]["code"], -32600);
    let _signalled = prompt_attempted_tx.send(());
    write.shutdown().await.unwrap();
    serving.await.unwrap().unwrap();
    backend.await.unwrap().unwrap();
    std::fs::remove_file(socket).unwrap();
}
