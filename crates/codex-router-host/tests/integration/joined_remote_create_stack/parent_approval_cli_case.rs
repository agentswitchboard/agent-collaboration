//! `approvals/DEL-15` V13 through the compiled `agent-collaboration approval` CLI: a shell
//! holding its parent session's externally provisioned `SWITCHBOARD_MCP_BEARER_TOKEN` lists,
//! reads, decides and passes on a delegate's requests over Mac A's owner socket against real
//! Central; a decide and a pass-on whose replies Central holds after committing print the
//! exact UUIDv7 they were sent with, and that id recovers each first answer; the same shell
//! without the token is refused at the Hop 1 gate with nothing sent; and neither the bearer
//! nor the session secret ever appears on stdout or stderr.
//!
//! Ignored by default: it runs the CLI binary the caller built, named by
//! `AGENT_COLLABORATION_BINARY`, so it never exercises a stale or missing build.
#![expect(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    reason = "Joined E2E cases fail at the unexpected boundary."
)]

use std::time::Duration;

use fleet_runtime::PausePoint;
use serde_json::{Value, json};

use super::fixture::TwoMacRemoteCreateStack;
use super::parent_approval_support::{
    ChildHolder, parent_proof, request_log_size, request_state, retained_operation, text,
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

/// Runs the CLI write while Central's reply waits after its commit, then lets the Mac's
/// 30-second budget run out: the CLI prints the lost write and the UUIDv7 it sent (exit 3).
async fn cli_with_reply_held(
    stack: &TwoMacRemoteCreateStack,
    bearer: &str,
    words: &[&str],
) -> (CliRun, String) {
    let central = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .unwrap();
    let mut held = central
        .runtime()
        .pause_points()
        .hold_central(PausePoint::BeforeParentApprovalReply);
    let control = async {
        held.until_held().await;
        stack.clock.advance(Duration::from_secs(30)).unwrap();
        held
    };
    let (run, held) = tokio::join!(approval_cli(stack, Some(bearer), words), control);
    held.release();
    assert_eq!(run.code, Some(3), "{} / {}", run.stdout, run.stderr);
    let printed = run.json();
    assert_eq!(printed["kind"], "refused", "{printed}");
    assert_eq!(printed["value"]["kind"], "answerLost", "{printed}");
    assert_eq!(printed["value"]["reason"]["kind"], "write", "{printed}");
    let operation_id = printed["value"]["reason"]["operationId"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        uuid::Uuid::parse_str(&operation_id)
            .unwrap()
            .get_version_num(),
        7
    );
    (run, operation_id)
}

#[tokio::test]
#[ignore = "runs the compiled CLI: `cargo build -p agent-collaboration`, then set AGENT_COLLABORATION_BINARY=target/debug/agent-collaboration and run with --run-ignored only"]
async fn the_compiled_cli_answers_a_delegates_request_as_the_parent_it_holds_the_bearer_of() {
    // Arrange: a live parent on Mac A, its delegate's request waiting on real Central.
    let stack = TwoMacRemoteCreateStack::start_for_cli().await;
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

    // Act / Assert: a pass-on names its exact new destination.
    let passing = holder.raise(&child, 2).await;
    tap.next().await.release().await;
    let passed = approval_cli(&stack, Some(&bearer), &["pass-on", passing.as_str()]).await;
    assert_eq!(passed.code, Some(0), "{}", passed.stderr);
    assert_eq!(
        passed.json()["value"],
        json!({"kind": "passedOn", "to": {"kind": "people"}})
    );

    // Act / Assert (R48): a decide and a pass-on whose replies Central holds after
    // committing print the exact id they were sent with; that id recovers each first answer.
    let deciding = holder.raise(&child, 3).await;
    tap.next().await.release().await;
    let (lost_decide, decide_id) = cli_with_reply_held(
        &stack,
        &bearer,
        &["decide", deciding.as_str(), "--option", "1"],
    )
    .await;
    assert_eq!(retained_operation(&stack, &decide_id).await.len(), 1);
    assert_eq!(holder.take_ending().await.request_id(), &deciding);
    let retained = retained_operation(&stack, &decide_id).await;
    let replayed = approval_cli(
        &stack,
        Some(&bearer),
        &[
            "decide",
            deciding.as_str(),
            "--option",
            "1",
            "--operation-id",
            &decide_id,
        ],
    )
    .await;
    assert_eq!(replayed.code, Some(0), "{}", replayed.stderr);
    assert_eq!(replayed.json()["value"]["kind"], "savedDecision");
    assert_eq!(retained_operation(&stack, &decide_id).await, retained);

    let losing = holder.raise(&child, 4).await;
    tap.next().await.release().await;
    let (lost_pass_on, pass_on_id) =
        cli_with_reply_held(&stack, &bearer, &["pass-on", losing.as_str()]).await;
    let retained = retained_operation(&stack, &pass_on_id).await;
    assert_eq!(retained.len(), 1);
    let replayed_pass_on = approval_cli(
        &stack,
        Some(&bearer),
        &["pass-on", losing.as_str(), "--operation-id", &pass_on_id],
    )
    .await;
    assert_eq!(
        replayed_pass_on.code,
        Some(0),
        "{}",
        replayed_pass_on.stderr
    );
    assert_eq!(
        replayed_pass_on.json()["value"],
        json!({"kind": "passedOn", "to": {"kind": "people"}})
    );
    assert_eq!(retained_operation(&stack, &pass_on_id).await, retained);

    // Assert: no credential reached either stream.
    let secret = proof.secret.expose_secret().to_owned();
    for run in [
        &bearerless,
        &listed,
        &read,
        &decided,
        &passed,
        &lost_decide,
        &replayed,
        &lost_pass_on,
        &replayed_pass_on,
    ] {
        for stream in [&run.stdout, &run.stderr] {
            assert!(!stream.contains(&bearer), "bearer printed");
            assert!(!stream.contains(&secret), "session secret printed");
        }
    }
    drop(holder);
    stack.close().await;
}
