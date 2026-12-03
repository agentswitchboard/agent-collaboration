use std::{
    future::{Future, ready},
    os::unix::fs::PermissionsExt,
    path::Path,
    pin::Pin,
    sync::Arc,
};

use collaboration_client::central_tool_port::MessageCallerRefusal;
use collaboration_client::switchboard_coordination_ports::message_tools::{
    AdmittedLocalSession, DirectMessageWrite, MessageInboxPage, MessageInboxRead,
    MessageOperationFuture, MessageSendOutcome, MessageToolRefusal, MessageToolResult,
    MessageUnitPort, MessageWriteStatus, RequestId, SessionId,
};
use collaboration_mcp::test_support::ServedCollaborationApi;
use collaboration_service::{
    ApplicationFixture,
    collaboration_application::message_operations::{
        MessageOperations, MessageSessionDirectory, MessageSessionPresence, V0MessageAdmission,
    },
};

const REQUEST: &str = "019a0000-0000-7000-8000-000000000026";
const TARGET: &str =
    r#"{"machineId":"019a0000-0000-7000-8000-000000000027","sessionId":"other-mac"}"#;
const MARK: &str = "2026-11-23T02:00:00Z";

struct CliFixture;

impl MessageSessionDirectory for CliFixture {
    fn lookup<'lookup>(
        &'lookup self,
        session_id: &'lookup SessionId,
    ) -> Pin<Box<dyn Future<Output = MessageSessionPresence> + Send + 'lookup>> {
        Box::pin(ready(if session_id.as_str() == "message-fixture-caller" {
            MessageSessionPresence::KnownOnce
        } else {
            MessageSessionPresence::UnknownSession
        }))
    }
}

impl MessageUnitPort for CliFixture {
    fn read_inbox<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        read: MessageInboxRead,
    ) -> MessageOperationFuture<'call, MessageInboxPage> {
        assert_eq!(
            caller.address().session_id.as_str(),
            "message-fixture-caller"
        );
        match read {
            MessageInboxRead::Recent { limit } => assert_eq!(limit, 5),
            MessageInboxRead::Exact {
                message_id,
                machine_id,
            } => {
                assert_eq!(message_id.as_str(), REQUEST);
                if let Some(machine_id) = machine_id {
                    assert_eq!(&machine_id, &caller.address().machine_id);
                }
            }
        }
        Box::pin(ready(Ok(MessageInboxPage {
            messages: Vec::new(),
        })))
    }

    #[expect(
        clippy::unwrap_used,
        reason = "the static fixture mark must be a valid timestamp"
    )]
    fn submit<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        write: DirectMessageWrite,
    ) -> MessageOperationFuture<'call, MessageSendOutcome> {
        assert_eq!(
            caller.address().session_id.as_str(),
            "message-fixture-caller"
        );
        assert_eq!(
            caller.address().machine_id.as_str(),
            "019a0000-0000-7000-8000-000000000028"
        );
        assert_eq!(write.to.session_id.as_str(), "other-mac");
        assert_eq!(write.body.as_str(), "hello");
        Box::pin(ready(Ok(MessageSendOutcome::InOutbox {
            request_id: write.request_id,
            flush_at: MARK.parse().unwrap(),
        })))
    }

    fn request_status<'call>(
        &'call self,
        caller: &'call AdmittedLocalSession,
        request_id: RequestId,
    ) -> MessageOperationFuture<'call, MessageWriteStatus> {
        assert_eq!(
            caller.address().session_id.as_str(),
            "message-fixture-caller"
        );
        assert_eq!(request_id.as_str(), REQUEST);
        Box::pin(ready(Ok(MessageWriteStatus::NotConfirmed)))
    }
}

#[expect(clippy::unwrap_used, reason = "the CLI fixture must execute")]
async fn command(directory: &Path, caller: &str, arguments: &[&str]) -> std::process::Output {
    tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args(arguments)
        .args(["--json", "--service-directory"])
        .arg(directory)
        .env("CLAUDE_CODE_SESSION_ID", caller)
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("SWITCHBOARD_SESSION_ID")
        .output()
        .await
        .unwrap()
}

#[tokio::test]
async fn cli_send_and_status_use_the_harness_report_on_the_served_unix_socket() {
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let fixture = Arc::new(CliFixture);
    let ops = MessageOperations::new(
        Arc::new(V0MessageAdmission::new(
            "019a0000-0000-7000-8000-000000000028".parse().unwrap(),
            fixture.clone(),
        )),
        fixture,
        Arc::new(router_clock::ManualClock::new(MARK.parse().unwrap())),
    );
    let application = ApplicationFixture::new(
        "00000000-0000-4000-8000-000000000301",
        "00000000-0000-4000-8000-000000000302",
    )
    .unwrap()
    .build()
    .with_messages(ops);
    let api = ServedCollaborationApi::start(directory.path(), application).unwrap();

    let send = command(
        directory.path(),
        "message-fixture-caller",
        &[
            "message",
            "send",
            "--to",
            TARGET,
            "--body",
            "hello",
            "--request-id",
            REQUEST,
        ],
    )
    .await;
    assert!(send.status.success(), "{send:?}");
    let schemas = collaboration_client::protocol::protocol_type_schemas().unwrap();
    let send_record: serde_json::Value = serde_json::from_slice(&send.stdout).unwrap();
    assert!(jsonschema::is_valid(
        &schemas["MessageToolResult_for_MessageSendOutcome"],
        &send_record,
    ));
    let send =
        serde_json::from_slice::<MessageToolResult<MessageSendOutcome>>(&send.stdout).unwrap();
    assert_eq!(
        send,
        MessageToolResult::Returned(MessageSendOutcome::InOutbox {
            request_id: REQUEST.parse().unwrap(),
            flush_at: MARK.parse().unwrap(),
        })
    );

    let args = ["message", "status", "--request-id", REQUEST];
    let status = command(directory.path(), "message-fixture-caller", &args).await;
    assert!(status.status.success(), "{status:?}");
    let status =
        serde_json::from_slice::<MessageToolResult<MessageWriteStatus>>(&status.stdout).unwrap();
    assert_eq!(
        status,
        MessageToolResult::Returned(MessageWriteStatus::NotConfirmed)
    );

    let status = command(directory.path(), "unknown", &args).await;
    assert_eq!(status.status.code(), Some(3));
    let status =
        serde_json::from_slice::<MessageToolResult<MessageWriteStatus>>(&status.stdout).unwrap();
    assert_eq!(
        status,
        MessageToolResult::Refused(MessageToolRefusal::Caller(
            MessageCallerRefusal::UnknownSession
        ))
    );
    let inbox = command(
        directory.path(),
        "message-fixture-caller",
        &["message", "inbox", "--limit", "5"],
    )
    .await;
    assert!(inbox.status.success(), "{inbox:?}");
    let shown: serde_json::Value = serde_json::from_slice(&inbox.stdout).unwrap();
    assert!(jsonschema::is_valid(
        &schemas["MessageToolResult_for_MessageInboxPage"],
        &shown
    ));
    let page = serde_json::from_value::<MessageToolResult<MessageInboxPage>>(shown).unwrap();
    let MessageToolResult::Returned(page) = page else {
        panic!("expected an inbox page, got {page:?}");
    };
    assert!(page.messages.is_empty());
    let link = format!("router://019a0000-0000-7000-8000-000000000028/push/{REQUEST}");
    for (flag, value) in [("--message-id", REQUEST), ("--link", link.as_str())] {
        let exact = command(
            directory.path(),
            "message-fixture-caller",
            &["message", "inbox", flag, value],
        )
        .await;
        assert!(exact.status.success(), "{exact:?}");
        assert_eq!(
            serde_json::from_slice::<MessageToolResult<MessageInboxPage>>(&exact.stdout).unwrap(),
            MessageToolResult::Returned(MessageInboxPage {
                messages: Vec::new()
            })
        );
    }
    // The removed --acknowledge flag is refused (messages/D11).
    let old_form = command(
        directory.path(),
        "message-fixture-caller",
        &["message", "inbox", "--acknowledge", "W10"],
    )
    .await;
    assert!(!old_form.status.success(), "{old_form:?}");

    // SWITCHBOARD_SESSION_ID works as fallback when no harness env var is set,
    // and as an explicit override when multiple harness env vars collide.
    let fallback_inbox = tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args([
            "message",
            "inbox",
            "--limit",
            "5",
            "--json",
            "--service-directory",
        ])
        .arg(directory.path())
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env("SWITCHBOARD_SESSION_ID", "message-fixture-caller")
        .output()
        .await
        .unwrap();
    assert!(fallback_inbox.status.success(), "{fallback_inbox:?}");

    let override_inbox = tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args([
            "message",
            "inbox",
            "--limit",
            "5",
            "--json",
            "--service-directory",
        ])
        .arg(directory.path())
        .env("CODEX_THREAD_ID", "nested-codex")
        .env("CLAUDE_CODE_SESSION_ID", "nested-claude")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env("SWITCHBOARD_SESSION_ID", "message-fixture-caller")
        .output()
        .await
        .unwrap();
    assert!(override_inbox.status.success(), "{override_inbox:?}");

    // Unknown SWITCHBOARD_SESSION_ID is still verified and refused with recovery guidance.
    let unknown_plain = tokio::process::Command::new(env!("CARGO_BIN_EXE_agent-collaboration"))
        .args(["message", "inbox", "--limit", "5", "--service-directory"])
        .arg(directory.path())
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env("SWITCHBOARD_SESSION_ID", "invented-session-id")
        .output()
        .await
        .unwrap();
    assert_eq!(unknown_plain.status.code(), Some(3));
    let unknown_text = String::from_utf8_lossy(&unknown_plain.stdout);
    assert!(
        unknown_text.contains("SWITCHBOARD_SESSION_ID")
            && unknown_text.contains("agent-collaboration whoami"),
        "expected actionable unknownSession text, got: {unknown_text}"
    );
    api.stop().await.unwrap();
}
