use super::*;

#[expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    reason = "The compiled CLI journey requires exact frames, output records and peer setup."
)]
pub(super) async fn check_prompt_records() {
    // This is deliberately a compiled-CLI test. Each outcome comes from a real
    // API discovery plus a deterministic ACP peer, then is decoded through
    // the public closed DTO rather than constructed as a fixture record.
    let root = conversation_socket_root().expect("private fixture directory");
    let service_id = "00000000-0000-4000-8000-0000c0dec001";
    let epoch = "00000000-0000-4000-8000-0000c0dec002";
    let endpoint = json!({"serviceId":service_id,"endpointId":"codex-local"});
    let description = serde_json::from_value(json!({
        "endpoint":endpoint,"label":"record fixture",
        "availability":{"state":"available","observedAt":"2026-09-19T00:00:00Z"},
        "channels":[{"kind":"acp","transport":"unixJsonLines","path":"acp.sock",
            "schemaDigest":format!("sha256:{}", collaboration_client::protocol::ACP_SCHEMA_DIGEST)}]
    }))
    .expect("endpoint description");
    let identity = collaboration_service::ApplicationFixture::new(service_id, epoch)
        .expect("identity")
        .with_endpoints(vec![description])
        .expect("endpoint");
    let served =
        collaboration_mcp::test_support::ServedCollaborationApi::start(&root, (identity).build())
            .expect("serve collaboration API");
    let acp = tokio::net::UnixListener::bind(root.join("acp.sock")).expect("ACP bind");
    let (interrupt_prompt_seen, interrupt_prompt_ready) = tokio::sync::oneshot::channel();
    let peer = tokio::spawn(async move {
        let mut interrupt_prompt_seen = Some(interrupt_prompt_seen);
        for outcome in ["create", "success", "rejected", "deadline", "interrupt"] {
            let (stream, _) = acp.accept().await.expect("ACP accept");
            let (reader, mut writer) = stream.into_split();
            let mut lines = BufReader::new(reader).lines();
            let initialize: Value = serde_json::from_str(
                &lines
                    .next_line()
                    .await
                    .expect("init read")
                    .expect("init frame"),
            )
            .expect("init JSON");
            assert_eq!(initialize["method"], "initialize");
            writer.write_all(format!("{}\n", json!({"jsonrpc":"2.0","id":initialize["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true},"authMethods":[]}})).as_bytes()).await.expect("init response");
            let creation: Value = serde_json::from_str(
                &lines
                    .next_line()
                    .await
                    .expect("new read")
                    .expect("new frame"),
            )
            .expect("new JSON");
            assert_eq!(creation["method"], "session/new");
            let session_id = format!("{outcome}-thread");
            writer.write_all(format!("{}\n", json!({"jsonrpc":"2.0","id":creation["id"],"result":{"sessionId":session_id}})).as_bytes()).await.expect("new response");
            if outcome == "create" {
                continue;
            }
            let (stream, _) = acp.accept().await.expect("prompt ACP accept");
            let (reader, mut writer) = stream.into_split();
            let mut lines = BufReader::new(reader).lines();
            let initialize: Value = serde_json::from_str(
                &lines
                    .next_line()
                    .await
                    .expect("prompt init read")
                    .expect("prompt init frame"),
            )
            .expect("prompt init JSON");
            assert_eq!(initialize["method"], "initialize");
            writer.write_all(format!("{}\n", json!({"jsonrpc":"2.0","id":initialize["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true},"authMethods":[]}})).as_bytes()).await.expect("prompt init response");
            let load: Value = serde_json::from_str(
                &lines
                    .next_line()
                    .await
                    .expect("load read")
                    .expect("load frame"),
            )
            .expect("load JSON");
            assert_eq!(load["method"], "session/load");
            assert_eq!(
                load.pointer("/params/_meta/codex-router~1replayHistory"),
                Some(&json!(false))
            );
            writer
                .write_all(
                    format!(
                        "{}\n",
                        json!({"jsonrpc":"2.0","id":load["id"],"result":{"sessionId":session_id}})
                    )
                    .as_bytes(),
                )
                .await
                .expect("load response");
            let prompt: Value = serde_json::from_str(
                &lines
                    .next_line()
                    .await
                    .expect("prompt read")
                    .expect("prompt frame"),
            )
            .expect("prompt JSON");
            assert_eq!(prompt["method"], "session/prompt");
            match outcome {
                "success" => writer.write_all(format!("{}\n", json!({"jsonrpc":"2.0","id":prompt["id"],"result":{"stopReason":"end_turn","_meta":{"codexRouter":{"effectiveModel":"gpt-5.6-sol","effectiveEffort":"low","effectiveAccess":"workspace-write","settingsObservation":{"kind":"observed","source":"threadStart","observedAt":"2026-09-19T00:00:00Z","routerAccess":"workspace-write","nativeSandbox":null,"permissionProfile":null,"approvalPolicy":null,"approvalsReviewer":null}},"codex-router/finalReply":{"kind":"available","text":"CLI final answer"}}}})).as_bytes()).await.expect("success response"),
                "rejected" => writer.write_all(format!("{}\n", json!({"jsonrpc":"2.0","id":prompt["id"],"error":{"code":-32603,"message":"fixture rejection","data":{"kind":"nativeRejected"}}})).as_bytes()).await.expect("rejection response"),
                "deadline" | "interrupt" => {
                    if outcome == "interrupt" {
                        interrupt_prompt_seen
                            .take()
                            .expect("one interrupt signal")
                            .send(())
                            .expect("interrupt signal");
                    }
                    assert!(tokio::time::timeout(Duration::from_secs(5), lines.next_line())
                        .await.expect("caller detaches").expect("ACP read").is_none(),
                        "wait expiry and Ctrl-C must not send session/cancel");
                }
                _ => panic!("fixed fixture outcomes"),
            }
        }
    });

    let create = tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args([
            "conversation",
            "create",
            "--endpoint",
            "codex-local",
            "--model",
            "gpt-5.6-sol",
            "--effort",
            "low",
            "--access",
            "workspace-write",
            "--cwd",
        ])
        .arg(&root)
        .args(["--service-directory"])
        .arg(&root)
        .arg("--json")
        .env("CODEX_THREAD_ID", "record-creator")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .output()
        .await
        .expect("create output");
    assert!(create.status.success());
    let output_lines: Vec<_> = String::from_utf8_lossy(&create.stdout)
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(output_lines.len(), 2, "one operation start and one outcome");
    let started: collaboration_client::protocol::ConversationRecord =
        serde_json::from_str(&output_lines[0]).expect("operation start");
    let outcome: collaboration_client::protocol::ConversationCreateOutcome =
        serde_json::from_str(&output_lines[1]).expect("create outcome");
    let (
        collaboration_client::protocol::ConversationRecord::ConversationCreateStarted {
            operation_id,
        },
        collaboration_client::protocol::ConversationCreateOutcome::Created {
            operation_id: result_id,
            ..
        },
    ) = (started, outcome)
    else {
        panic!("create must print the operation ID before its result")
    };
    assert_eq!(operation_id, result_id);

    async fn prompt(root: &std::path::Path, timeout_seconds: u64) -> std::process::Output {
        tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
            .args([
                "conversation",
                "prompt",
                "--endpoint",
                "codex-local",
                "--new",
                "--model",
                "gpt-5.6-sol",
                "--effort",
                "low",
                "--access",
                "workspace-write",
                "--cwd",
            ])
            .arg(root)
            .args(["--text", "contract proof", "--timeout-seconds"])
            .arg(timeout_seconds.to_string())
            .args(["--service-directory"])
            .arg(root)
            .arg("--json")
            .env("CODEX_THREAD_ID", "record-prompter")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CURSOR_CONVERSATION_ID")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID")
            .output()
            .await
            .expect("prompt output")
    }
    let success = prompt(&root, 5).await;
    assert!(success.status.success());
    let success_result = create_prompt_result_line(&success.stdout);
    assert_eq!(success_result["kind"], "prompt");
    assert_eq!(success_result["prompt"]["kind"], "completed");
    assert_eq!(
        success_result["prompt"]["settlement"]["detail"]["kind"],
        "codexPrompt"
    );
    assert_eq!(
        success_result["prompt"]["settlement"]["detail"]["output"],
        json!({"kind":"available","text":"CLI final answer"})
    );
    assert!(
        success_result["prompt"]["settlement"]["detail"]
            .get("updates")
            .is_none()
    );
    assert!(success_result["prompt"].get("operationId").is_none());

    let rejected = prompt(&root, 5).await;
    assert_eq!(rejected.status.code(), Some(4));
    let rejected_result = create_prompt_result_line(&rejected.stdout);
    assert_eq!(rejected_result["kind"], "error");
    assert_eq!(rejected_result["error"]["kind"], "afterCreate");
    assert_eq!(
        rejected_result["error"]["target"]["sessionId"],
        "rejected-thread"
    );
    assert_eq!(rejected_result["error"]["source"]["code"], -32603);
    assert_eq!(
        rejected_result["error"]["source"]["data"]["kind"],
        "nativeRejected"
    );

    let deadline = prompt(&root, 1).await;
    assert_eq!(deadline.status.code(), Some(0));
    let deadline_result = create_prompt_result_line(&deadline.stdout);
    assert_eq!(deadline_result["prompt"]["kind"], "running");
    assert_eq!(
        deadline_result["prompt"]["target"]["sessionId"],
        "deadline-thread"
    );
    assert!(
        deadline_result["prompt"]["followUp"]
            .as_str()
            .expect("follow-up command")
            .contains("session inspect")
    );

    let mut interrupted = tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"));
    interrupted
        .args([
            "conversation",
            "prompt",
            "--endpoint",
            "codex-local",
            "--new",
            "--model",
            "gpt-5.6-sol",
            "--effort",
            "low",
            "--access",
            "workspace-write",
            "--cwd",
        ])
        .arg(&root)
        .args([
            "--text",
            "interrupt proof",
            "--timeout-seconds",
            "5",
            "--service-directory",
        ])
        .arg(&root)
        .arg("--json")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("CODEX_THREAD_ID", "record-interrupter")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID");
    let child = interrupted.spawn().expect("interrupt command");
    interrupt_prompt_ready
        .await
        .expect("interrupt prompt observed");
    // Let the compiled command's Ctrl-C listener register before delivering the
    // native interrupt; the peer has already observed the real prompt dispatch.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let pid = child.id().expect("child PID").to_string();
    let signal = tokio::process::Command::new("/bin/kill")
        .args(["-INT", &pid])
        .status()
        .await
        .expect("SIGINT command");
    assert!(signal.success());
    let interrupted = tokio::time::timeout(Duration::from_secs(5), child.wait_with_output())
        .await
        .expect("interrupt deadline")
        .expect("interrupt output");
    assert_eq!(interrupted.status.code(), Some(0));
    let interrupted_result = create_prompt_result_line(&interrupted.stdout);
    assert_eq!(interrupted_result["prompt"]["kind"], "running");
    assert_eq!(
        interrupted_result["prompt"]["target"]["sessionId"],
        "interrupt-thread"
    );

    tokio::time::timeout(Duration::from_secs(5), peer)
        .await
        .expect("peer deadline")
        .expect("peer join");
    served.stop().await.expect("collaboration API stops");
    std::fs::remove_file(root.join("acp.sock")).expect("ACP cleanup");
    std::fs::remove_dir(&root).expect("fixture cleanup");
}
