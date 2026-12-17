//! The compiled `agent-collaboration conversation create --target-machine-id` run inside an
//! admitted, directly opened Cursor chat: it finds the chat's real `0600` token file, names
//! Mac B's endpoint with Mac B's own `EndpointRef`, takes its creator from this Mac's
//! Router, and Central records the delegate it starts on Mac B under the Cursor chat.
//!
//! Ignored by default: it runs the CLI binary the caller built, named by
//! `AGENT_COLLABORATION_BINARY`, so it never exercises a stale or missing build.
use std::os::unix::fs::PermissionsExt as _;

use central_storage::{SqlValue, Statement};
use switchboard_session_registration::InteractiveAdmissionInput;

use super::fixture::TwoMacRemoteCreateStack;
use super::fixture_admissions::admit_approved;

const CURSOR_CHAT: &str = "cli-cursor-chat";
const OPERATION_ID: &str = "019a0000-0000-7000-8000-000000003301";
const BINARY_VARIABLE: &str = "AGENT_COLLABORATION_BINARY";

#[tokio::test]
#[ignore = "runs the compiled CLI: `cargo build -p agent-collaboration`, then set AGENT_COLLABORATION_BINARY=target/debug/agent-collaboration and run with --run-ignored only"]
async fn the_compiled_cli_starts_a_delegate_on_another_mac_from_an_admitted_cursor_chat() {
    // Arrange: the CLI build under test, and a Cursor chat admitted on Mac A whose token
    // file sits where the CLI run against Mac A's service directory looks for it.
    let binary = std::env::var_os(BINARY_VARIABLE).unwrap_or_else(|| {
        panic!("{BINARY_VARIABLE} must name the built agent-collaboration executable")
    });
    let stack = TwoMacRemoteCreateStack::start_for_cli().await;
    let mac_a = &stack.mac_a;
    let mac_b = &stack.mac_b;
    let admitted = admit_approved(
        &stack.central,
        &mac_a.admission_beside_service_directory(),
        InteractiveAdmissionInput {
            session_id: CURSOR_CHAT.to_owned(),
            workspace_id: stack.workspace_a.as_str().to_owned(),
            harness: Some("cursor".to_owned()),
            approval_id: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        std::fs::metadata(&admitted.token_file)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    let destination = serde_json::json!({
        "serviceId": mac_b.endpoint.service_id,
        "endpointId": "claude-local",
    })
    .to_string();

    // Act: no --from; the creator comes from the chat's harness and this Mac's Router.
    let output = tokio::process::Command::new(binary)
        .args(["conversation", "create", "--endpoint", &destination])
        .args(["--target-machine-id", mac_b.machine_id.as_str()])
        .args(["--operation-id", OPERATION_ID])
        .args(["--mode", "acceptEdits", "--access", "workspace-write"])
        .arg("--cwd")
        .arg(mac_b.root.path())
        .args(["--timeout-seconds", "300", "--json", "--service-directory"])
        .arg(&mac_a.service_directory)
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("SWITCHBOARD_SESSION_ID")
        .env("CURSOR_CONVERSATION_ID", CURSOR_CHAT)
        .output()
        .await
        .unwrap();

    // Assert: the CLI reports the created delegate, and Central recorded it on Mac B under
    // the admitted Cursor chat.
    let printed = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(0), "{printed}");
    assert!(printed.contains(r#""kind":"created""#), "{printed}");
    let delegates = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap()
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT s.current_machine_id FROM actor_machine_sessions s \
                  JOIN actor_delegates d ON d.delegate_session_id = s.central_session_id \
                  WHERE d.parent_session_id = ?",
            args: vec![SqlValue::Text(
                admitted.central_session_id.as_str().to_owned(),
            )],
        })
        .await
        .unwrap()
        .rows;
    assert_eq!(
        delegates,
        vec![vec![SqlValue::Text(mac_b.machine_id.as_str().to_owned())]],
        "Central must record the Mac B delegate under the admitted Cursor chat"
    );

    stack.close().await;
}
