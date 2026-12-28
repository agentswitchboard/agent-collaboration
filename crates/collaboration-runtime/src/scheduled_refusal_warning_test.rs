use super::{Fixture, TEXT, THREAD, TURN, approval, failed, resolution};
use router_clock::ClockInstant;
use serde_json::{Value, json};
use std::{io::Seek as _, sync::Arc, time::Duration};

#[tokio::test]
async fn only_the_unanswered_scheduled_request_logs_a_refusal() {
    let output = Arc::new(tempfile::tempfile().unwrap());
    let subscriber = tracing_subscriber::fmt()
        .json()
        .without_time()
        .with_max_level(tracing::Level::WARN)
        .with_writer(output.clone())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let fixture = Fixture::new();
    let (task, mut server) = fixture.started("idle").await;
    let mut resolved = approval();
    resolved["id"] = json!(1);
    let mut resolved_notice = resolution();
    resolved_notice["params"]["requestId"] = json!(1);
    let mut unanswered = approval();
    unanswered["params"]["command"] = json!("private-command");
    unanswered["params"]["cwd"] = json!("/private-path");

    server.send(resolved).await;
    let deadline = ClockInstant::ZERO.after(Duration::from_secs(60));
    fixture.clock.not_due_check_now(deadline).await;
    let wait = fixture.clock.active_waits()[0];
    server.send(resolved_notice).await;
    fixture.clock.wait_until_dropped(wait.id).await;
    fixture.clock.advance(Duration::from_secs(1)).unwrap();
    server.send(unanswered).await;
    fixture
        .clock
        .not_due_check_now(deadline.after(Duration::from_secs(1)))
        .await;
    assert_eq!(output.metadata().unwrap().len(), 0);
    fixture.clock.advance(Duration::from_secs(60)).unwrap();
    server.cancelled().await;
    let reason = "The scheduled turn needed an approval that went unanswered.";
    fixture.terminal(task, failed(reason)).await;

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
            "interrupt_turn":true
        })
    );
}
