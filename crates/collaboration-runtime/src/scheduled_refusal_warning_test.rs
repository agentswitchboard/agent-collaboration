use super::{Fixture, Outcome, TEXT, THREAD, TURN, approval, resolution};
use serde_json::{Value, json};
use std::{io::Seek as _, sync::Arc};

#[tokio::test]
async fn only_the_unanswered_scheduled_request_logs_a_refusal() {
    check_single_refusal(false).await;
}

#[tokio::test]
async fn oversized_command_logs_once_and_leaves_the_turn_running() {
    check_single_refusal(true).await;
}

async fn check_single_refusal(oversized: bool) {
    let output = Arc::new(tempfile::tempfile().unwrap());
    let subscriber = tracing_subscriber::fmt()
        .json()
        .without_time()
        .with_max_level(tracing::Level::WARN)
        .with_writer(output.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let fixture = Fixture::new();
    let mut peer = fixture.approvals();
    let (task, mut server) = fixture.started("idle").await;
    let mut resolved = approval();
    resolved["id"] = json!(1);
    let mut resolved_notice = resolution();
    resolved_notice["params"]["requestId"] = json!(1);
    let mut unanswered = approval();
    unanswered["params"]["command"] = json!("private-command");
    unanswered["params"]["cwd"] = json!("/private-path");

    server.send(resolved).await;
    let first = peer.asks.recv().await.unwrap();
    server.send(resolved_notice).await;
    assert_eq!(peer.ends.recv().await.unwrap().0, *first.waiting_request());
    if oversized {
        unanswered["params"]["command"] = json!("private-command".repeat(1024 * 1024 / 15 + 1));
    }
    server.send(unanswered).await;
    let reason = if oversized {
        "Approval request is too large to send"
    } else {
        let ask = peer.asks.recv().await.unwrap();
        assert_eq!(output.metadata().unwrap().len(), 0);
        peer.expire(&ask);
        "Approval request timed out"
    };
    server.unanswered(reason).await;
    assert!(peer.asks.try_recv().is_err());
    server.send(super::completion("completed")).await;
    fixture.terminal(task, Outcome::TurnFinished {}).await;

    let mut reader = output.as_ref();
    reader.rewind().unwrap();
    let log = std::io::read_to_string(reader).unwrap();
    assert!(!log.contains("private-"));
    assert!(!log.contains(TEXT));
    assert_eq!(log.lines().count(), 1);
    let event: Value = serde_json::from_str(&log).unwrap();
    assert_eq!(event["level"], "WARN");
    assert_eq!(
        event["fields"],
        json!({
            "message":"native Codex request refused",
            "thread_id":THREAD,
            "turn_id":TURN,
            "method":"item/commandExecution/requestApproval",
            "request_id":"0",
            "reason":reason,
            "interrupt_turn":false
        })
    );
}
