//! A known fork failure has a durable reason. Uncertain effects never start another fork.
use crate::support::command_rig::{Rig, driver, person, workspace};
use router_clock::RuntimeClock;
use sqlx::Connection;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;
use switchboard_session_calls::{CommandAction, CommandEnding, CommandNextMove};
use switchboard_session_command_service::{CommandStep, CommandStepProbe, ForkOutcome};
use switchboard_session_log::{CommandEndOutcome, CommandEvent, SessionLogEventPayload};
use switchboard_session_payloads::{CommandReceiptState, CommandRefusalCode as Reason};

fn fork() -> CommandAction {
    CommandAction::ForkSession { cut_item_id: None }
}

async fn assert_saved_refusal(rig: &Rig, reason: Reason, next: CommandNextMove, forks: usize) {
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("parent", Some(&workspace(1))).await;
    let request = rig.command(&session, &rig.new_request_id(), fork());
    let answer = rig.ending(&sender, request.clone()).await;
    let receipt = rig
        .writer
        .receipt(&session.key, request.request_id.as_str())
        .await
        .expect("receipt read")
        .expect("recorded refusal");
    assert_eq!(receipt.state, CommandReceiptState::FailedBeforeEffect);
    assert_eq!(receipt.refusal, Some(reason));
    assert_eq!(
        answer,
        CommandEnding::Refused {
            reason,
            next,
            event_number: Some(receipt.latest_event_number),
            expected_sequence: None,
        }
    );
    assert_eq!(rig.ending(&sender, request.clone()).await, answer);
    let rows = rig
        .writer
        .request_events(&session.key, request.request_id.as_str())
        .await
        .expect("events");
    assert_eq!(rows.len(), 3);
    assert_eq!(
        rows.last().expect("ending").record.payload,
        SessionLogEventPayload::Command {
            command: CommandEvent::Ended {
                outcome: CommandEndOutcome::FailedBeforeEffect { reason }
            },
        }
    );
    assert_eq!(rig.agent.forks(), forks);
    assert!(rig.central.registrations().is_empty());
}

#[tokio::test]
async fn connection_lost_before_send_records_unavailable_without_asking_the_agent() {
    let rig = Rig::open().await;
    rig.agent.disconnect();
    assert_saved_refusal(
        &rig,
        Reason::ForkUnavailable,
        CommandNextMove::NewRequestId,
        0,
    )
    .await;
}

#[tokio::test]
async fn a_copy_that_could_not_be_kept_records_unavailable_after_dispatch() {
    let rig = Rig::open().await;
    rig.agent
        .script_fork(ForkOutcome::Refused(Reason::ForkUnavailable));
    assert_saved_refusal(
        &rig,
        Reason::ForkUnavailable,
        CommandNextMove::NewRequestId,
        1,
    )
    .await;
}

#[tokio::test]
async fn a_definite_fork_refusal_is_replayed_without_another_agent_call() {
    let rig = Rig::open().await;
    rig.agent
        .script_fork(ForkOutcome::Refused(Reason::ForkRefused));
    assert_saved_refusal(&rig, Reason::ForkRefused, CommandNextMove::Nothing, 1).await;
}

#[tokio::test]
async fn cold_fork_uses_worker_capabilities_without_a_restore() {
    let rig = Rig::open().await;
    rig.agent.set_loaded(false);
    rig.agent
        .daily
        .unknown_capabilities
        .store(true, Ordering::SeqCst);
    rig.agent.script_fork(ForkOutcome::Unsupported);
    assert_saved_refusal(&rig, Reason::ForkUnsupported, CommandNextMove::Nothing, 1).await;
    assert_eq!(
        rig.agent.calls(),
        vec![crate::support::made_up_agent::AgentCall::Fork { cut: None }]
    );
}

#[derive(Default)]
struct ReceiptReads(AtomicUsize);

impl CommandStepProbe for ReceiptReads {
    fn reached(&self, step: CommandStep) {
        if step == CommandStep::ForkReceiptChecked {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
}

#[tokio::test]
async fn a_permanent_writer_refusal_checks_once_then_leaves_only_the_claim() {
    let reads = Arc::new(ReceiptReads::default());
    let rig = Rig::open_with_steps(reads.clone()).await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("parent", Some(&workspace(1))).await;
    rig.agent.script_fork(ForkOutcome::Forked {
        child_session_id: "child".parse().expect("child"),
    });
    // Hide the claim only inside the final group's savepoint. The real writer
    // refuses Ended with RequestNotOnRecord and rolls the whole member back.
    let mut db = sqlx::SqliteConnection::connect(&format!("sqlite://{}", rig.path.display()))
        .await
        .expect("log");
    sqlx::query(
        "CREATE TRIGGER refuse_fork AFTER INSERT ON session_events
                 WHEN NEW.event_kind='forked' BEGIN
                   DELETE FROM session_command_receipts WHERE request_id=NEW.request_id;
                 END",
    )
    .execute(&mut db)
    .await
    .expect("fixture trigger");
    db.close().await.expect("close fixture connection");
    let request = rig.command(&session, &rig.new_request_id(), fork());
    let retry = rig.clock.monotonic_now().after(Duration::from_millis(100));
    let answer = tokio::select! {
        answer = rig.ending(&sender, request.clone()) => answer,
        () = rig.clock.not_due_check_now(retry) => panic!("a permanent refusal scheduled another save"),
    };
    assert_eq!(reads.0.load(Ordering::SeqCst), 1);
    assert!(rig.clock.active_waits().is_empty());
    let row = rig
        .writer
        .receipt(&session.key, request.request_id.as_str())
        .await
        .expect("receipt")
        .expect("claim");
    assert_eq!(row.state, CommandReceiptState::Claimed);
    assert_eq!(
        answer,
        CommandEnding::MayHaveHappened {
            event_number: row.latest_event_number
        }
    );
    assert_eq!(rig.ending(&sender, request).await, answer);
    assert_eq!(rig.agent.forks(), 1);
    assert_eq!(rig.central.registrations().len(), 1);
}

#[tokio::test]
async fn a_stopped_writer_leaves_the_claim_without_a_retry_or_a_readback() {
    use crate::support::made_up_agent::CallHold;
    use switchboard_session_calls::CommandResponse;
    use switchboard_session_ports::SessionCommandPort;

    let reads = Arc::new(ReceiptReads::default());
    let mut rig = Rig::open_with_steps(reads.clone()).await;
    let sender = driver(person(1), &workspace(1));
    let session = rig.add_session("stopped-writer", Some(&workspace(1))).await;
    let hold = Arc::new(CallHold::default());
    *rig.central.fork_binding_hold.lock().expect("binding hold") = Some(hold.clone());
    rig.agent.script_fork(ForkOutcome::Forked {
        child_session_id: "child".parse().expect("child"),
    });
    let request = rig.command(&session, &rig.new_request_id(), fork());
    let service = rig.service.clone();
    let mut caller = std::pin::pin!(service.submit_command(&sender, request.clone()));
    tokio::select! {
        () = hold.arrived() => {}
        result = &mut caller => panic!("answered before child binding: {result:?}"),
    }
    rig.abort_writer().await;
    hold.release();
    let retry = rig.clock.monotonic_now().after(Duration::from_millis(100));
    let reply = tokio::select! {
        reply = &mut caller => reply,
        () = rig.clock.not_due_check_now(retry) => panic!("writer stop scheduled a retry"),
    };
    assert!(matches!(
        reply,
        CommandResponse::Answered {
            ending: CommandEnding::MayHaveHappened { event_number: 2 },
            ..
        }
    ));
    assert_eq!(reads.0.load(Ordering::SeqCst), 0);
    assert!(rig.clock.active_waits().is_empty());
    assert_eq!(rig.submit(&sender, request).await, reply);
    assert_eq!(rig.agent.forks(), 1);
}
