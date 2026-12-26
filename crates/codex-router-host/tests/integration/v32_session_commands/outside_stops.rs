//! A stop that another client sent, past the command owner (D37), through the real adapter: the
//! waiting prompts wait until someone sends, although the agent ends the stopped turn as
//! finished, and what someone asks for after that stop holds.

#![expect(
    clippy::expect_used,
    reason = "A rig that cannot reach its scripted turn must fail its test."
)]

use switchboard_session_calls::{CommandAction, CommandEnding};
use switchboard_session_log::WaitingState;
use tokio::io::AsyncWriteExt;
use tokio::net::UnixListener;

use super::commands::{auto, local_owner, person, queue, start, started};
use super::rig::FixtureAgent;

const RUNNING: &str = "the running turn";
const FIRST: &str = "first waiting prompt";
const SECOND: &str = "second waiting prompt";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Then {
    Nothing,
    StopAgain,
    Resume,
}

async fn after_an_outside_stop(then: Then) {
    let rig = start(FixtureAgent::FinishesDespiteStop, 1).await;
    let signal = UnixListener::bind(rig.output_signal_path()).expect("output barrier");
    let session = rig.session(1);
    let owner = local_owner(person(1));
    let (_, running) = rig.send(&owner, 1, auto(RUNNING)).await;
    let (turn, _) = started(&running);
    let mut waiting = Vec::new();
    for words in [FIRST, SECOND] {
        let (request_id, queued) = rig.send(&owner, 1, queue(words)).await;
        assert!(matches!(queued, CommandEnding::Queued { .. }), "{queued:?}");
        waiting.push(request_id);
    }
    rig.stop_from_another_client(&session).await;
    let (mut held, _) = signal.accept().await.expect("the agent read the stop");

    match then {
        Then::Nothing => {}
        Then::StopAgain => {
            let stop = CommandAction::InterruptTurn {
                target_turn_id: turn.clone(),
            };
            let (_, answer) = rig.send(&owner, 1, stop).await;
            assert!(
                matches!(&answer, CommandEnding::StopRequested { turn_id, .. } if *turn_id == turn),
                "a turn that is already stopping: {answer:?}"
            );
        }
        Then::Resume => {
            let (_, answer) = rig.send(&owner, 1, CommandAction::ResumeQueue).await;
            assert!(
                matches!(answer, CommandEnding::QueueChanged { .. }),
                "{answer:?}"
            );
        }
    }
    held.write_all(b"output").await.expect("end the turn");

    if then == Then::Resume {
        for request_id in &waiting {
            rig.until_user_item_logged(&session, request_id).await;
        }
        rig.until_owner_idle(&session).await;
        assert_eq!(rig.held_prompted_texts(), [RUNNING, FIRST, SECOND]);
        assert!(rig.waiting(&session).await.is_empty());
    } else {
        rig.until_turn_end_logged(&session, &turn).await;
        // The turn-end watch decides after the end is saved: it pauses both or starts one.
        let left = loop {
            let left = rig.waiting(&session).await;
            if left.len() < 2 || left.iter().all(|entry| entry.state == WaitingState::Paused) {
                break left;
            }
            tokio::task::yield_now().await;
        };
        let left: Vec<_> = left.into_iter().map(|entry| entry.request_id).collect();
        assert_eq!(
            left, waiting,
            "{then:?}: nothing starts by itself after a stop"
        );
        assert_eq!(rig.held_prompted_texts(), [RUNNING]);
    }
    rig.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_turn_that_finishes_despite_the_stop_holds_the_queue() {
    after_an_outside_stop(Then::Nothing).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_stop_of_a_stopping_turn_is_accepted() {
    after_an_outside_stop(Then::StopAgain).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resume_after_the_stop_runs_the_queue_when_the_turn_ends() {
    after_an_outside_stop(Then::Resume).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conversation_close_and_reopen_before_the_watch_sees_the_end_requires_resume() {
    use collaboration_contracts::ProviderConversationBackend;
    use collaboration_protocol::{
        ConversationCloseRequest, ConversationOperationSettlement as Settlement,
        ConversationOperationWaitOutput as Output, ConversationOperationWaitRequest,
        ConversationReopenRequest, OperationId, PositiveSeconds,
    };

    let rig = start(FixtureAgent::Antigravity, 1).await;
    let session = rig.session(1);
    let owner = local_owner(person(1));
    let (_, running) = rig.send(&owner, 1, auto(RUNNING)).await;
    let (turn, _) = started(&running);
    rig.until_agent_read("session/prompt", 1).await;
    let (id, queued) = rig.send(&owner, 1, queue(FIRST)).await;
    assert!(matches!(queued, CommandEnding::Queued { .. }), "{queued:?}");
    let before = rig.waiting(&session).await;
    assert!(
        matches!(before.as_slice(), [entry] if entry.request_id == id && entry.state == WaitingState::Queued && entry.version == 1)
    );

    let held = rig.service.hold_command_owner_for_test(&session.key).await;
    let backend = rig.supervisor.as_ref();
    let wait = |operation_id| {
        backend.wait(ConversationOperationWaitRequest {
            operation_id,
            timeout_seconds: PositiveSeconds::try_from(30).expect("bound"),
        })
    };
    let close = OperationId::generate();
    backend
        .close(ConversationCloseRequest {
            operation_id: close.clone(),
            target: session.target.clone(),
            generation: None,
            requested_by: session.target.clone().into(),
            approver: session.target.clone().into(),
        })
        .await
        .expect("close admitted");
    assert!(matches!(wait(close).await.expect("close settled").output,
        Output::Available { settlement: Settlement::Closed { target, .. } } if target == session.target));
    let reopen = OperationId::generate();
    backend
        .reopen(ConversationReopenRequest {
            operation_id: reopen.clone(),
            target: session.target.clone(),
            generation: None,
            requested_by: session.target.clone().into(),
            approver: session.target.clone().into(),
        })
        .await
        .expect("reopen admitted");
    assert!(matches!(wait(reopen).await.expect("reopen settled").output,
        Output::Available { settlement: Settlement::Reopened { target } } if target == session.target));
    rig.until_turn_end_logged(&session, &turn).await;
    assert_eq!(rig.waiting(&session).await, before);
    drop(held);

    let after = loop {
        let waiting = rig.waiting(&session).await;
        if waiting != before {
            break waiting;
        }
        tokio::task::yield_now().await;
    };
    assert!(
        matches!(after.as_slice(), [entry] if entry.request_id == id && entry.state == WaitingState::Paused && entry.version == 2),
        "{after:?}"
    );
    assert_eq!(rig.prompted_texts(), [RUNNING]);
    let (_, resumed) = rig.send(&owner, 1, CommandAction::ResumeQueue).await;
    assert!(
        matches!(resumed, CommandEnding::QueueChanged { .. }),
        "{resumed:?}"
    );
    rig.until_agent_read("session/prompt", 2).await;
    rig.until_owner_idle(&session).await;
    assert_eq!(rig.prompted_texts(), [RUNNING, FIRST]);
    assert_eq!(rig.logged_user_items(&session, &id).await.len(), 1);
    assert!(rig.waiting(&session).await.is_empty());
    rig.shutdown().await;
}
