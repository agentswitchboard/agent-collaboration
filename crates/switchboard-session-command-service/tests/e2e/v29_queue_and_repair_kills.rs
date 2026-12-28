//! V29 (R61, R67, R72, D35): a queue change and a restart's pause repair, the owner killed by
//! SIGABRT around each. A delete is in the log whole, with its saved answer, or not at all; a
//! restart killed right after pausing the waiting prompts left that pause whole, and the next
//! restarts never pause them a second time.

use switchboard_session_calls::{
    CommandAction, CommandEnding, PromptPart, PromptSettings, QueueChange, RequestStanding,
};
use switchboard_session_log::WaitingState;

use crate::child_runs::{
    ask, command_kinds, entries, first_request, kill_child, resend, resend_as, restart_pauses,
    second_request, standing,
};
use crate::support::command_rig::{count_events_of_request, version};

fn queue_waits() -> CommandAction {
    CommandAction::QueuePrompt {
        parts: vec![PromptPart::Text {
            text: "waits".into(),
        }],
        settings: PromptSettings::unchanged(),
    }
}

/// The child's delete of its queued first request, at the version the queue answered.
fn delete_first() -> CommandAction {
    CommandAction::DeleteQueued {
        target_request_id: first_request(),
        expected_version: version(1),
    }
}

#[tokio::test]
async fn only_a_durable_hand_back_allows_a_retry_after_a_crash() {
    for cut in ["ClaimFlushed", "AgentAnswered", "QueueChangeFlushed"] {
        let run = kill_child("handback", cut);
        assert!(run.effects().is_empty());
        let (rig, session) = run.reopen().await;
        rig.service.dispatch_waiting(&session.key).await;
        let waiting = rig.waiting(&session).await;
        assert_eq!(waiting, rig.rebuilt(&session).await);
        let status = standing(&ask(&rig, &session).await);
        let answer = resend(&rig, &session, queue_waits()).await;
        let events = command_kinds(&rig, &session, first_request().as_str()).await;
        assert_eq!(rig.agent.call_count(), 0);
        let handed_back = cut == "QueueChangeFlushed";
        if handed_back {
            assert_eq!(
                events,
                ["commandQueued", "commandClaimed", "commandHandedBack"]
            );
            assert_eq!(entries(&waiting), [(first_request(), WaitingState::Paused)]);
            assert_eq!(status, Some(RequestStanding::Paused));
            assert!(
                matches!(answer, CommandEnding::Queued {order, version, ..} if order.get() == 1 && version.get() == 3)
            );
        } else {
            assert_eq!(
                events,
                ["commandQueued", "commandClaimed", "commandEntryChanged"]
            );
            assert!(
                matches!(&waiting[..], [entry] if entry.request_id==first_request() && entry.hold_reason == Some(switchboard_session_payloads::WaitingReason::MayHaveBeenSent))
            );
            assert_eq!(status, Some(RequestStanding::MayHaveHappened));
            assert!(matches!(answer, CommandEnding::MayHaveHappened { .. }));
        }
        resend_as(
            &rig,
            &session,
            &second_request(),
            CommandAction::ResumeQueue,
        )
        .await;
        rig.service.dispatch_waiting(&session.key).await;
        assert_eq!(
            rig.agent.prompt_calls_for(&first_request()),
            usize::from(handed_back)
        );
    }
}

#[tokio::test]
async fn a_delete_killed_after_its_save_is_whole_and_a_resend_gets_its_saved_answer() {
    let run = kill_child("delete", "QueueChangeFlushed");
    let (rig, session) = run.reopen().await;
    let delete = second_request();
    assert_eq!(
        command_kinds(&rig, &session, delete.as_str()).await,
        ["commandReceived", "commandEntryChanged", "commandEnded"],
        "the delete's receipt, its change and its ending are saved together"
    );
    assert!(rig.waiting(&session).await.is_empty(), "the entry left");
    assert_eq!(rig.rebuilt(&session).await, rig.waiting(&session).await);
    assert_eq!(
        standing(&ask(&rig, &session).await),
        Some(RequestStanding::Cancelled)
    );
    let saved_number = rig
        .writer
        .request_events(&session.key, delete.as_str())
        .await
        .expect("events")
        .last()
        .expect("the delete's ending")
        .event_number;
    for _ in 0..2 {
        let ending = resend_as(&rig, &session, &delete, delete_first()).await;
        assert_eq!(
            ending,
            CommandEnding::QueueChanged {
                event_number: saved_number,
                change: QueueChange::Deleted,
            },
            "a repeat gets the saved answer and changes nothing"
        );
    }
    assert_eq!(
        command_kinds(&rig, &session, delete.as_str()).await.len(),
        3,
        "the repeats saved nothing more"
    );
    assert_eq!(rig.agent.prompt_calls_for(&first_request()), 0);
    assert!(run.effects().is_empty(), "the deleted prompt never ran");
}

#[tokio::test]
async fn a_delete_killed_before_its_save_is_absent_and_can_still_be_sent() {
    let run = kill_child("delete", "BeforeChange");
    let (rig, session) = run.reopen().await;
    let delete = second_request();
    assert!(
        command_kinds(&rig, &session, delete.as_str())
            .await
            .is_empty(),
        "no part of the delete is in the log"
    );
    let waiting = rig.waiting(&session).await;
    assert_eq!(
        entries(&waiting),
        [(first_request(), WaitingState::Paused)],
        "the entry stays, paused by the restart (D35)"
    );
    assert_eq!(rig.rebuilt(&session).await, waiting);
    let current =
        std::num::NonZeroU32::new(waiting.first().expect("entry").version).expect("version");
    let ending = resend_as(
        &rig,
        &session,
        &delete,
        CommandAction::DeleteQueued {
            target_request_id: first_request(),
            expected_version: current,
        },
    )
    .await;
    assert!(
        matches!(
            ending,
            CommandEnding::QueueChanged {
                change: QueueChange::Deleted,
                ..
            }
        ),
        "{ending:?}"
    );
    assert!(rig.waiting(&session).await.is_empty());
    assert!(run.effects().is_empty());
}

#[tokio::test]
async fn restarts_killed_right_after_their_pause_repair_pause_the_queue_exactly_once() {
    let run = kill_child("queue", "ReceiptFlushed");
    let path = run.log_path();
    assert_eq!(
        restart_pauses(&path).await,
        0,
        "the killed first run paused nothing"
    );
    run.kill_again("repair", "AfterRestartRepair");
    assert_eq!(
        restart_pauses(&path).await,
        1,
        "the restart killed after its repair left its pause whole on disk"
    );
    run.kill_again("repair", "AfterRestartRepair");
    assert_eq!(
        restart_pauses(&path).await,
        1,
        "a second killed restart repairs nothing more"
    );
    let (rig, session) = run.reopen().await;
    assert_eq!(restart_pauses(&path).await, 1, "nor does a third");
    let waiting = rig.waiting(&session).await;
    assert_eq!(entries(&waiting), [(first_request(), WaitingState::Paused)]);
    assert_eq!(
        rig.rebuilt(&session).await,
        waiting,
        "the waiting list equals what the events alone rebuild"
    );
    assert_eq!(
        standing(&ask(&rig, &session).await),
        Some(RequestStanding::Paused)
    );
    let ending = resend(&rig, &session, queue_waits()).await;
    assert!(matches!(ending, CommandEnding::Queued { .. }), "{ending:?}");
    let rig = rig.restart().await;
    let session = rig.adopt_session("killed").await;
    assert_eq!(restart_pauses(&path).await, 1, "nor a fourth");
    assert_eq!(rig.waiting(&session).await, waiting);
    assert_eq!(count_events_of_request(&path, &second_request()).await, 0);
    assert_eq!(rig.agent.call_count(), 0);
    assert!(run.effects().is_empty());
}
