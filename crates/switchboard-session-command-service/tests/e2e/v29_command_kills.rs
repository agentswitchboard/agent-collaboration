//! V29 (R60, R61, R62, R71, R78, R80, D35): the real command owner on the real log file, killed
//! at each step of a prompt, a queued prompt and a staged prompt. After every kill the next run
//! answers honestly, a resend of the same request gets the saved answer, and no request reaches
//! the agent twice.

use switchboard_session_calls::{
    CommandAction, CommandEnding, PromptPart, PromptSettings, RequestStanding, RequestStatusOutcome,
};
use switchboard_session_log::WaitingState;
use switchboard_session_payloads::CommandRefusalCode;

use crate::child_runs::{ask, first_request, kill_child, resend};
use crate::support::command_rig::count_rows;

fn auto_first() -> CommandAction {
    CommandAction::AutoPrompt {
        parts: vec![PromptPart::Text {
            text: "first".into(),
        }],
        settings: PromptSettings::unchanged(),
    }
}

fn queue_waits() -> CommandAction {
    CommandAction::QueuePrompt {
        parts: vec![PromptPart::Text {
            text: "waits".into(),
        }],
        settings: PromptSettings::unchanged(),
    }
}

fn standing(outcome: &RequestStatusOutcome) -> Option<RequestStanding> {
    match outcome {
        RequestStatusOutcome::OnRecord { standing, .. } => Some(*standing),
        _ => None,
    }
}

#[tokio::test]
async fn killed_before_the_receipt_is_no_record_and_the_id_is_then_retired() {
    let run = kill_child("auto", "BeforeSubmit");
    let (rig, session) = run.reopen().await;
    let outcome = ask(&rig, &session).await;
    assert!(
        matches!(outcome, RequestStatusOutcome::NotAdmitted { .. }),
        "{outcome:?}"
    );
    let ending = resend(&rig, &session, auto_first()).await;
    assert!(
        matches!(
            ending,
            CommandEnding::Refused {
                reason: CommandRefusalCode::RequestRetired,
                ..
            }
        ),
        "a late copy after a final not-admitted never runs: {ending:?}"
    );
    assert!(run.effects().is_empty());
    assert_eq!(rig.agent.call_count(), 0);
}

#[tokio::test]
async fn killed_after_the_receipt_and_claim_may_have_happened_and_is_never_sent_again() {
    for kill_at in ["ReceiptFlushed", "ClaimFlushed", "AgentAnswered"] {
        let run = kill_child("auto", kill_at);
        let (rig, session) = run.reopen().await;
        assert_eq!(
            standing(&ask(&rig, &session).await),
            Some(RequestStanding::MayHaveHappened),
            "{kill_at}"
        );
        let ending = resend(&rig, &session, auto_first()).await;
        assert!(
            matches!(ending, CommandEnding::MayHaveHappened { .. }),
            "{kill_at}: the saved answer, {ending:?}"
        );
        let expected_effects = usize::from(kill_at == "AgentAnswered");
        assert_eq!(run.effects().len(), expected_effects, "{kill_at}");
        assert_eq!(
            rig.agent.prompt_calls_for(&first_request()),
            0,
            "{kill_at}: a claimed request is never sent again (R61)"
        );
        assert!(rig.waiting(&session).await.is_empty(), "{kill_at}");
    }
}

#[tokio::test]
async fn killed_after_the_placement_is_placed_and_a_resend_gets_the_start() {
    let run = kill_child("auto", "PlacementFlushed");
    let (rig, session) = run.reopen().await;
    assert_eq!(
        standing(&ask(&rig, &session).await),
        Some(RequestStanding::Placed),
        "placed is never reported as ran (R62)"
    );
    let ending = resend(&rig, &session, auto_first()).await;
    assert!(
        matches!(ending, CommandEnding::Started { .. }),
        "{ending:?}"
    );
    assert_eq!(run.effects(), [format!("start {}", first_request())]);
    assert_eq!(rig.agent.prompt_calls_for(&first_request()), 0);
}

#[tokio::test]
async fn a_queued_prompt_killed_after_its_receipt_is_paused_by_the_restart_and_kept() {
    let run = kill_child("queue", "ReceiptFlushed");
    let (rig, session) = run.reopen().await;
    let waiting = rig.waiting(&session).await;
    assert_eq!(waiting.len(), 1);
    assert_eq!(
        waiting[0].state,
        WaitingState::Paused,
        "D35: paused before anything is served"
    );
    assert_eq!(rig.rebuilt(&session).await, waiting);
    assert_eq!(
        standing(&ask(&rig, &session).await),
        Some(RequestStanding::Paused)
    );
    let ending = resend(&rig, &session, queue_waits()).await;
    assert!(matches!(ending, CommandEnding::Queued { .. }), "{ending:?}");
    // A second restart repairs nothing more.
    let rig = rig.restart().await;
    let session = rig.adopt_session("killed").await;
    assert_eq!(rig.waiting(&session).await, waiting);
    assert!(run.effects().is_empty());
}

#[tokio::test]
async fn a_staged_body_flushed_without_its_receipt_is_swept_and_the_request_is_not_admitted() {
    let run = kill_child("stage", "BodyFlushed");
    let path = run.folder.path().join("session-log.sqlite");
    assert_eq!(
        count_rows(&path, "SELECT COUNT(*) FROM session_body_blobs").await,
        1,
        "the body was flushed before the kill"
    );
    let (rig, session) = run.reopen().await;
    assert_eq!(
        count_rows(&path, "SELECT COUNT(*) FROM session_body_blobs").await,
        0,
        "a body no receipt names is swept at start-up (R78)"
    );
    let outcome = ask(&rig, &session).await;
    assert!(
        matches!(outcome, RequestStatusOutcome::NotAdmitted { .. }),
        "{outcome:?}"
    );
    assert!(run.effects().is_empty());
}
