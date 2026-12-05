//! `approvals/DEL-15` V13 through the compiled `agent-collaboration approval` CLI: a shell
//! holding its parent session's externally provisioned `SWITCHBOARD_MCP_BEARER_TOKEN` lists,
//! reads and decides a delegate's request over Mac A's owner socket against real Central; the
//! same shell without the token is refused at the Hop 1 gate with nothing sent; and neither
//! the bearer nor the session secret ever appears on stdout or stderr.
//!
//! Ignored by default: it runs the CLI binary the caller built, named by
//! `AGENT_COLLABORATION_BINARY`, so it never exercises a stale or missing build.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "Joined E2E cases fail at the unexpected boundary."
)]

use serde_json::Value;

use super::fixture::TwoMacRemoteCreateStack;
use super::parent_approval_support::{
    ChildHolder, parent_proof, request_log_size, request_state, text,
};

const PARENT_OPERATION: &str = "019a0000-0000-7000-8000-00000000d171";
const BINARY_VARIABLE: &str = "AGENT_COLLABORATION_BINARY";

struct CliRun {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl CliRun {
    fn json(&self) -> Value {
        serde_json::from_str(self.stdout.trim())
            .unwrap_or_else(|error| panic!("{error}: {} / {}", self.stdout, self.stderr))
    }
}

async fn approval_cli(
    stack: &TwoMacRemoteCreateStack,
    bearer: Option<&str>,
    words: &[&str],
) -> CliRun {
    let binary = std::env::var_os(BINARY_VARIABLE).unwrap_or_else(|| {
        panic!("{BINARY_VARIABLE} must name the built agent-collaboration executable")
    });
    let mut command = tokio::process::Command::new(binary);
    command
        .arg("approval")
        .args(words)
        .args(["--json", "--service-directory"])
        .arg(&stack.mac_a.service_directory)
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CURSOR_CONVERSATION_ID")
        .env_remove("ANTIGRAVITY_CONVERSATION_ID")
        .env_remove("SWITCHBOARD_SESSION_ID")
        .env_remove("SWITCHBOARD_MCP_BEARER_TOKEN");
    if let Some(bearer) = bearer {
        command.env("SWITCHBOARD_MCP_BEARER_TOKEN", bearer);
    }
    let output = command.output().await.unwrap();
    CliRun {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

#[tokio::test]
#[ignore = "runs the compiled CLI: `cargo build -p agent-collaboration`, then set AGENT_COLLABORATION_BINARY=target/debug/agent-collaboration and run with --run-ignored only"]
async fn the_compiled_cli_answers_a_delegates_request_as_the_parent_it_holds_the_bearer_of() {
    // Arrange: a live parent on Mac A, its delegate's request waiting on real Central.
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let (parent, _, bearer) = stack
        .mac_a
        .start_operator_session(
            PARENT_OPERATION,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let proof = parent_proof(&stack, &parent).await;
    let mut holder = ChildHolder::open(&stack).await;
    let child = holder.delegate_of(&stack, &proof.central_session_id).await;
    let request = holder.raise(&child, 1).await;
    tap.next().await.release().await;
    let log_before = request_log_size(&stack).await;

    // Act / Assert (R49): no bearer, no call.
    let bearerless = approval_cli(&stack, None, &["list"]).await;
    assert_eq!(bearerless.code, Some(3), "{}", bearerless.stderr);
    let refused = bearerless.json();
    assert_eq!(refused["kind"], "refused", "{refused}");
    assert_eq!(
        refused["value"]["kind"], "authenticationRequired",
        "{refused}"
    );
    assert_eq!(request_log_size(&stack).await, log_before);

    // Act / Assert (R48, R50): the provisioned bearer lists, reads and decides as the parent.
    let listed = approval_cli(&stack, Some(&bearer), &["list"]).await;
    assert_eq!(listed.code, Some(0), "{}", listed.stderr);
    let page = listed.json();
    assert_eq!(
        page["value"]["items"][0]["requestId"],
        request.as_str(),
        "{page}"
    );
    assert_eq!(page["value"]["next"], Value::Null, "{page}");
    let read = approval_cli(&stack, Some(&bearer), &["read", request.as_str()]).await;
    assert_eq!(read.code, Some(0), "{}", read.stderr);
    assert_eq!(read.json()["value"]["kind"], "request");
    let decided = approval_cli(
        &stack,
        Some(&bearer),
        &["decide", request.as_str(), "--option", "1"],
    )
    .await;
    assert_eq!(decided.code, Some(0), "{}", decided.stderr);
    assert_eq!(decided.json()["value"]["kind"], "savedDecision");
    assert_eq!(holder.take_ending().await.request_id(), &request);
    assert_eq!(request_state(&stack, &request).await[0][0], text("ended"));

    // Assert: no credential reached either stream.
    let secret = proof.secret.expose_secret().to_owned();
    for run in [&bearerless, &listed, &read, &decided] {
        for stream in [&run.stdout, &run.stderr] {
            assert!(!stream.contains(&bearer), "bearer printed");
            assert!(!stream.contains(&secret), "session secret printed");
        }
    }
    drop(holder);
    stack.close().await;
}
