//! CLI subprocess proof for conversation failures before any ACP dispatch.

use serde_json::Value;
use serde_json::json;
use std::os::unix::fs::PermissionsExt as _;
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Keep the service socket below SUN_LEN even in a worktree-local TMPDIR.
fn conversation_socket_root() -> std::io::Result<std::path::PathBuf> {
    tempfile::Builder::new()
        .prefix("")
        .rand_bytes(4)
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in("/tmp")
        .map(tempfile::TempDir::keep)
}

#[expect(
    clippy::expect_used,
    reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
)]
#[expect(
    clippy::indexing_slicing,
    reason = "The fixture protocol and assertions use established positions in their prepared inputs."
)]
fn create_result_line(stdout: &[u8]) -> Value {
    let lines: Vec<_> = String::from_utf8_lossy(stdout)
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(lines.len(), 2, "create operation ID precedes its result");
    let started: collaboration_client::protocol::ConversationRecord =
        serde_json::from_str(&lines[0]).expect("operation start record");
    assert!(matches!(
        started,
        collaboration_client::protocol::ConversationRecord::ConversationCreateStarted { .. }
    ));
    serde_json::from_str(&lines[1]).expect("create result JSON")
}

#[expect(
    clippy::expect_used,
    reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
)]
#[expect(
    clippy::indexing_slicing,
    reason = "The fixture protocol and assertions use established positions in their prepared inputs."
)]
fn preflight_create_error_line(stdout: &[u8]) -> Value {
    let lines = String::from_utf8_lossy(stdout)
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>();
    assert_eq!(
        lines.len(),
        1,
        "preflight validation failures must not emit a create-start record"
    );
    serde_json::from_str(&lines[0]).expect("preflight error JSON")
}

#[expect(
    clippy::expect_used,
    reason = "Invalid test fixtures must fail immediately instead of masking the failed setup."
)]
#[expect(
    clippy::indexing_slicing,
    reason = "The fixture protocol and assertions use established positions in their prepared inputs."
)]
fn create_prompt_result_line(stdout: &[u8]) -> Value {
    let lines: Vec<_> = String::from_utf8_lossy(stdout)
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        lines.len(),
        2,
        "create operation ID precedes prompt outcome"
    );
    let started: collaboration_client::protocol::ConversationRecord =
        serde_json::from_str(&lines[0]).expect("operation start");
    assert!(matches!(
        started,
        collaboration_client::protocol::ConversationRecord::ConversationOperationStarted { .. }
    ));
    let value: Value = serde_json::from_str(&lines[1]).expect("create prompt outcome");
    if value["kind"] != "error" {
        let _: collaboration_client::ConversationCreatePromptOutcome =
            serde_json::from_value(value.clone()).expect("typed create prompt outcome");
    }
    value
}

#[tokio::test]
async fn standalone_create_manifest_preflight_reports_no_effect_without_acp_dispatch() {
    // Arrange: no manifest or control peer exists, so the compiled command cannot
    // discover an ACP endpoint, much less dispatch `session/new`.
    let directory = std::env::temp_dir().join(format!(
        "conversation-manifest-preflight-{}",
        uuid::Uuid::now_v7()
    ));
    std::fs::create_dir(&directory).expect("private fixture directory");
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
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
                "/tmp",
                "--service-directory",
            ])
            .arg(&directory)
            .arg("--json")
            .output(),
    )
    .await
    .expect("CLI deadline")
    .expect("CLI output");

    // Assert: this is a truthful pre-dispatch failure, rather than uncertainty
    // about a conversation that might have been created.
    assert_eq!(output.status.code(), Some(3));
    assert!(output.stderr.is_empty());
    let record: Value = preflight_create_error_line(&output.stdout);
    let typed_record: collaboration_client::protocol::ConversationRecord =
        serde_json::from_value(record.clone()).expect("published ConversationRecord");
    assert_eq!(record["kind"], "conversationError");
    assert_eq!(record["target"], Value::Null);
    assert_eq!(record["error"]["effect"], "none");
    assert_eq!(record["error"]["stage"], "manifest-read");
    assert!(matches!(
        typed_record,
        collaboration_client::protocol::ConversationRecord::ConversationError { .. }
    ));
    std::fs::remove_dir(&directory).expect("fixture cleanup");
}

mod prompt_records;
mod resumed_prompt;
use resumed_prompt::run_resumed_prompt_after_load;

enum ForkResponse {
    Lost,
    Pending,
    Created,
}

#[expect(
    clippy::expect_used,
    clippy::indexing_slicing,
    reason = "Exact ACP frames and a working service socket are prerequisites for these CLI assertions."
)]
async fn fork_cli(response: ForkResponse) -> std::process::Output {
    let root = conversation_socket_root().expect("private fixture directory");
    let service_id = "00000000-0000-4000-8000-000000000001";
    let epoch = "00000000-0000-4000-8000-000000000002";
    let endpoint = json!({"serviceId":service_id,"endpointId":"codex-local"});
    let description = serde_json::from_value(json!({
        "endpoint":endpoint,"label":"fork loss fixture",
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
    let options: &[&str] = if matches!(response, ForkResponse::Pending) {
        &["--json", "--timeout-seconds", "1"]
    } else {
        &["--json"]
    };
    let (finished, release) = tokio::sync::oneshot::channel();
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
        assert_eq!(
            creation["params"]["_meta"]["codexRouter"]["forkThreadId"],
            "source-thread"
        );
        assert_eq!(
            creation["params"]["_meta"]["codexRouter"]["operationId"],
            "019c6e27-e55b-73d1-87d8-4e01f1f75131"
        );
        match response {
            ForkResponse::Lost => {}
            ForkResponse::Pending => {
                // Hold the response until the CLI has returned its one-second timeout.
                let _ = release.await;
            }
            ForkResponse::Created => {
                drop(acp);
                writer.write_all(format!("{}\n", json!({"jsonrpc":"2.0","id":creation["id"],"result":{"sessionId":"forked-thread"}})).as_bytes()).await.expect("fork reply");
            }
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
                "--fork",
                "source-thread",
                "--model",
                "gpt-5.6-sol",
                "--effort",
                "low",
                "--access",
                "workspace-write",
                "--operation-id",
                "019c6e27-e55b-73d1-87d8-4e01f1f75131",
                "--cwd",
            ])
            .arg(&root)
            .args(["--text", "fork proof", "--service-directory"])
            .arg(&root)
            .args(options)
            .env("CODEX_THREAD_ID", "fork-requester")
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CURSOR_CONVERSATION_ID")
            .env_remove("ANTIGRAVITY_CONVERSATION_ID")
            .output(),
    )
    .await
    .expect("CLI deadline")
    .expect("CLI output");
    let _ = finished.send(());
    peer.await.expect("peer join");
    served.stop().await.expect("collaboration API stops");
    std::fs::remove_file(root.join("acp.sock")).expect("ACP cleanup");
    std::fs::remove_dir(&root).expect("fixture cleanup");
    output
}

#[tokio::test]
async fn pending_fork_returns_incomplete_without_sending_prompt() {
    let output = fork_cli(ForkResponse::Pending).await;
    assert_eq!(output.status.code(), Some(5), "{output:?}");
    let record: Value = serde_json::from_slice(&output.stdout).expect("CLI JSON");
    assert_eq!(record["kind"], "error");
    assert_eq!(record["error"]["kind"], "forkCreatePending");
    assert_eq!(record["error"]["promptSent"], false);
    assert_eq!(
        record["error"]["operationId"],
        "019c6e27-e55b-73d1-87d8-4e01f1f75131"
    );
}

#[tokio::test]
async fn created_fork_connect_failure_reports_target_and_unknown_effect() {
    let output = fork_cli(ForkResponse::Created).await;
    assert!(!output.status.success(), "{output:?}");
    let record: Value = serde_json::from_slice(&output.stdout).expect("CLI JSON");
    assert_eq!(record["kind"], "error");
    let error = &record["error"];
    assert_eq!(error["kind"], "afterCreate", "{record}");
    assert_eq!(error["effect"], "unknown");
    assert_eq!(
        error["createOperationId"],
        "019c6e27-e55b-73d1-87d8-4e01f1f75131"
    );
    assert_eq!(
        error["target"],
        json!({"endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"codex-local"},"sessionId":"forked-thread"})
    );
}

#[tokio::test]
async fn fork_response_loss_after_session_new_reports_unknown_without_replay() {
    let output = fork_cli(ForkResponse::Lost).await;
    assert_eq!(output.status.code(), Some(5));
    let record: Value = serde_json::from_slice(&output.stdout).expect("CLI JSON");
    let _: collaboration_client::protocol::ConversationRecord =
        serde_json::from_value(record.clone()).expect("published ConversationRecord");
    assert_eq!(record["kind"], "conversationError");
    assert_eq!(record["error"]["stage"], "fork");
    assert_eq!(record["error"]["effect"], "unknown");
}

#[tokio::test]
async fn fork_rejects_uninspectable_prompt_operation_id() {
    let output = tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args([
            "conversation",
            "prompt",
            "--endpoint",
            "codex-local",
            "--fork",
            "source-thread",
            "--prompt-operation-id",
            "019c6e27-e55b-73d1-87d8-4e01f1f75132",
            "--cwd",
            "/tmp",
            "--access",
            "workspace-write",
            "--text",
            "hello",
            "--json",
        ])
        .output()
        .await
        .expect("fork rejection output");
    assert_eq!(output.status.code(), Some(2));
    let error: Value = serde_json::from_slice(&output.stdout).expect("rejection JSON");
    assert_eq!(error["error"]["kind"], "unsupportedCapability");
    assert_eq!(
        error["error"]["message"],
        "omit the operation ID for Codex prompts; it is not inspectable"
    );
}

#[tokio::test]
async fn acp_initialize_response_loss_reports_no_effect_before_conversation_creation() {
    let root = conversation_socket_root().expect("private fixture directory");
    let service_id = "00000000-0000-4000-8000-000000000001";
    let epoch = "00000000-0000-4000-8000-000000000002";
    let description = serde_json::from_value(json!({
        "endpoint":{"serviceId":service_id,"endpointId":"codex-local"}, "label":"initialize loss fixture",
        "availability":{"state":"available","observedAt":"2026-09-19T00:00:00Z"},
        "channels":[{"kind":"acp","transport":"unixJsonLines","path":"acp.sock","schemaDigest":format!("sha256:{}", collaboration_client::protocol::ACP_SCHEMA_DIGEST)}]
    })).expect("endpoint description");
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
        let mut lines = BufReader::new(stream).lines();
        let initialize: Value = serde_json::from_str(
            &lines
                .next_line()
                .await
                .expect("init read")
                .expect("init frame"),
        )
        .expect("init JSON");
        assert_eq!(initialize["method"], "initialize");
        // The peer observed the dispatched initialization and deliberately loses its reply.
    });
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(5),
        tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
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
            .env("CODEX_THREAD_ID", "initialize-requester")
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
    assert_eq!(output.status.code(), Some(2));
    let record: Value = create_result_line(&output.stdout);
    let _: collaboration_client::protocol::ConversationRecord =
        serde_json::from_value(record.clone()).expect("published ConversationRecord");
    assert_eq!(record["kind"], "conversationError");
    assert_eq!(record["error"]["stage"], "initialize");
    assert_eq!(record["error"]["effect"], "none");
}

#[tokio::test]
async fn compiled_cli_conversation_records_deserialize_for_success_errors_deadline_and_interrupt() {
    prompt_records::check_prompt_records().await;
}

#[tokio::test]
async fn resumed_prompt_load_response_loss_retains_target_and_never_replays() {
    let output = run_resumed_prompt_after_load(None).await;

    assert_eq!(output.status.code(), Some(5));
    let record: Value = serde_json::from_slice(&output.stdout).expect("CLI JSON");
    assert_eq!(record["kind"], "conversationError");
    assert_eq!(
        record["target"],
        json!({
            "endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"codex-local"},
            "sessionId":"resumed-thread"
        })
    );
    assert_eq!(record["error"]["stage"], "load");
    assert_eq!(record["error"]["effect"], "unknown");
}

#[tokio::test]
async fn resumed_prompt_load_rejection_retains_target_code_and_data_without_prompt_replay() {
    let output = run_resumed_prompt_after_load(Some(json!({
        "code": -32050,
        "message": "fixture load rejected",
        "data": {"kind":"nativeRejected","stage":"load","reason":"fixture-policy"}
    })))
    .await;

    assert_eq!(output.status.code(), Some(4));
    let record: Value = serde_json::from_slice(&output.stdout).expect("CLI JSON");
    assert_eq!(record["kind"], "conversationError");
    assert_eq!(
        record["target"],
        json!({
            "endpoint":{"serviceId":"00000000-0000-4000-8000-000000000001","endpointId":"codex-local"},
            "sessionId":"resumed-thread"
        })
    );
    assert_eq!(record["error"]["stage"], "load");
    assert_eq!(record["error"]["effect"], "unknown");
    assert_eq!(record["error"]["code"], -32050);
    assert_eq!(
        record["error"]["data"],
        json!({"kind":"nativeRejected","stage":"load","reason":"fixture-policy"})
    );
}

#[path = "../conversation_fault_entry_paths/identity_override_tests.rs"]
mod identity_override_tests;
