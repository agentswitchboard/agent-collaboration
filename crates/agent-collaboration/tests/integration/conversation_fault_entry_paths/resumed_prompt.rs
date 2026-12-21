use super::*;

#[expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "Fixed test inputs and bounded fixture setup must fail the test when invalid."
)]
pub(super) async fn run_resumed_prompt_after_load(
    load_error: Option<Value>,
) -> std::process::Output {
    let root = conversation_socket_root().expect("private fixture directory");
    let service_id = "00000000-0000-4000-8000-000000000001";
    let epoch = "00000000-0000-4000-8000-000000000002";
    let description = serde_json::from_value(json!({
        "endpoint":{"serviceId":service_id,"endpointId":"codex-local"}, "label":"resumed load fixture",
        "availability":{"state":"available","observedAt":"2026-09-19T00:00:00Z"},
        "channels":[{"kind":"acp","transport":"unixJsonLines","path":"acp.sock","schemaDigest":format!("sha256:{}", collaboration_client::protocol::ACP_SCHEMA_DIGEST)}]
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
    let peer = tokio::spawn(async move {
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
        writer
            .write_all(format!("{}\n", json!({"jsonrpc":"2.0","id":initialize["id"],"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true},"authMethods":[]}})).as_bytes())
            .await
            .expect("init response");
        let load: Value = serde_json::from_str(
            &lines
                .next_line()
                .await
                .expect("load read")
                .expect("load frame"),
        )
        .expect("load JSON");
        assert_eq!(load["method"], "session/load");
        assert_eq!(load["params"]["sessionId"], "resumed-thread");
        if let Some(error) = load_error {
            writer
                .write_all(
                    format!(
                        "{}\n",
                        json!({"jsonrpc":"2.0","id":load["id"],"error":error})
                    )
                    .as_bytes(),
                )
                .await
                .expect("load rejection");
            assert!(
                lines
                    .next_line()
                    .await
                    .expect("post-rejection read")
                    .is_none(),
                "a rejected load must not prompt or replay"
            );
        } else {
            drop(lines);
            drop(writer);
            assert!(
                tokio::time::timeout(std::time::Duration::from_millis(250), acp.accept())
                    .await
                    .is_err(),
                "a lost load response must not trigger a second ACP connection or replay"
            );
        }
    });
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
            .args([
                "conversation",
                "prompt",
                "--endpoint",
                "codex-local",
                "--session",
                "resumed-thread",
                "--cwd",
            ])
            .arg(&root)
            .args(["--text", "resume proof", "--service-directory"])
            .arg(&root)
            .arg("--json")
            .env("CODEX_THREAD_ID", "resumed-requester")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CURSOR_CONVERSATION_ID")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID")
            .output(),
    )
    .await
    .expect("CLI deadline")
    .expect("CLI output");
    peer.await.expect("peer join");
    served.stop().await.expect("collaboration API stops");
    std::fs::remove_file(root.join("acp.sock")).expect("ACP cleanup");
    std::fs::remove_dir(&root).expect("fixture cleanup");
    output
}
