//! V31 (R62, R63): "what happened to request X?" asked many times, for requests in each state
//! and across Router restarts, never calls the agent, never resumes a paused prompt, and is
//! refused to anyone but the request's own sender holding drive.

use switchboard_session_calls::{
    CommandEnding, RequestStanding, RequestStatusOutcome, RequestStatusResponse,
};
use switchboard_session_events::{RecordingBehindReason, RecordingHealth, SessionLogCommitFailure};
use switchboard_session_log::{CommandEvent, SessionLogEventPayload};
use switchboard_session_payloads::CommandRefusalCode;

use crate::support::command_rig::{
    Rig, TestSession, auto, driver, person, queue, reader, request_id, workspace,
};
use crate::support::file_lock::{lock_the_file, unlock_the_file};
use crate::support::made_up_agent::Placement;

fn standing(outcome: &RequestStatusOutcome) -> Option<RequestStanding> {
    match outcome {
        RequestStatusOutcome::OnRecord { standing, .. } => Some(*standing),
        _ => None,
    }
}

#[tokio::test]
async fn a_hundred_questions_across_restarts_never_reach_the_agent() {
    let mut rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("asked", Some(&shared)).await;
    let sender = driver(person(2), &shared);

    // Placed: an auto prompt on an idle session starts a turn.
    let placed = rig.new_request_id();
    let ending = rig
        .ending(&sender, rig.command(&session, &placed, auto("first")))
        .await;
    assert!(
        matches!(ending, CommandEnding::Started { .. }),
        "{ending:?}"
    );
    // Queued: the turn runs, so a queued prompt waits.
    let queued = rig.new_request_id();
    let ending = rig
        .ending(&sender, rig.command(&session, &queued, queue("next")))
        .await;
    assert!(matches!(ending, CommandEnding::Queued { .. }), "{ending:?}");
    rig.agent.end_turn();
    // May have happened: the agent's answer is lost on the way back.
    rig.agent.set_placement(Placement::Lost);
    let lost = rig.new_request_id();
    let ending = rig
        .ending(&sender, rig.command(&session, &lost, auto("lost")))
        .await;
    assert!(
        matches!(ending, CommandEnding::MayHaveHappened { .. }),
        "{ending:?}"
    );
    let never_sent = request_id(9_999);

    let calls_before = rig.agent.call_count();
    let mut questions = 0;
    let mut answers = Vec::new();
    for round in 0..4 {
        for request in [&placed, &queued, &lost] {
            for _ in 0..9 {
                let outcome = rig.outcome(&sender, &session, request).await;
                answers.push((round, request.to_string(), standing(&outcome)));
                questions += 1;
            }
        }
        let not_admitted = rig.outcome(&sender, &session, &never_sent).await;
        assert!(
            matches!(not_admitted, RequestStatusOutcome::NotAdmitted { .. }),
            "{not_admitted:?}"
        );
        questions += 1;
        rig = rig.restart().await;
        rig.adopt_session("asked").await;
    }
    assert!(questions >= 100, "{questions} questions");
    assert_eq!(
        rig.agent.call_count(),
        calls_before,
        "no question ever reached the agent (R63)"
    );
    // After the first restart the waiting prompts are paused and stay paused (D35).
    let after_restart: Vec<_> = answers
        .iter()
        .filter(|(round, request, _)| *round > 0 && *request == queued.to_string())
        .map(|(_, _, standing)| *standing)
        .collect();
    assert!(
        after_restart
            .iter()
            .all(|standing| *standing == Some(RequestStanding::Paused)),
        "{after_restart:?}"
    );
    assert_eq!(
        rig.waiting(&session).await.len(),
        1,
        "nothing left the queue"
    );
    assert!(
        answers
            .iter()
            .filter(|(_, request, _)| *request == lost.to_string())
            .all(|(_, _, standing)| *standing == Some(RequestStanding::MayHaveHappened)),
        "a claim with nothing after it reads as may have happened, every time"
    );
}

#[tokio::test]
async fn only_the_request_s_own_sender_holding_drive_may_ask() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("owned", Some(&shared)).await;
    let request = rig.new_request_id();
    rig.ending(
        &driver(person(2), &shared),
        rig.command(&session, &request, auto("mine")),
    )
    .await;
    assert!(matches!(
        rig.status(&reader(person(3), &shared), &session, &request)
            .await,
        RequestStatusResponse::Refused
    ));
    assert!(matches!(
        rig.status(&driver(person(4), &shared), &session, &request)
            .await,
        RequestStatusResponse::Refused
    ));
}

#[tokio::test]
async fn a_retired_request_id_is_refused_forever_inline_and_after_a_restart() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("retired", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    let late = rig.new_request_id();
    let first = rig.outcome(&sender, &session, &late).await;
    assert!(
        matches!(first, RequestStatusOutcome::NotAdmitted { .. }),
        "{first:?}"
    );
    let ending = rig
        .ending(&sender, rig.command(&session, &late, auto("late")))
        .await;
    assert!(
        matches!(
            ending,
            CommandEnding::Refused {
                reason: switchboard_session_payloads::CommandRefusalCode::RequestRetired,
                ..
            }
        ),
        "{ending:?}"
    );
    let rig = rig.restart().await;
    rig.adopt_session("retired").await;
    let ending = rig
        .ending(&sender, rig.command(&session, &late, auto("late")))
        .await;
    assert!(
        matches!(
            ending,
            CommandEnding::Refused {
                reason: switchboard_session_payloads::CommandRefusalCode::RequestRetired,
                ..
            }
        ),
        "a late copy never runs after a final not-admitted, even after a restart: {ending:?}"
    );
    assert_eq!(rig.agent.call_count(), 0);
    assert_eq!(rig.outcome(&sender, &session, &late).await, first);
}

/// One save fails busy behind another connection's lock, which is then released: the writer
/// still reports recording behind, since nothing has saved since.
async fn fall_behind(rig: &Rig, session: &TestSession) {
    let holder = lock_the_file(&rig.path).await;
    let refused = rig
        .writer
        .commit_events(
            session.key.clone(),
            None,
            vec![rig.writer.new_event(SessionLogEventPayload::Command {
                command: CommandEvent::QueueResumed,
            })],
        )
        .await;
    unlock_the_file(holder).await;
    assert_eq!(
        refused.map(|_| ()),
        Err(SessionLogCommitFailure::NotSaved(
            RecordingBehindReason::Busy
        ))
    );
    assert_eq!(
        rig.writer.recording_health(&session.key),
        RecordingHealth::Behind(RecordingBehindReason::Busy)
    );
}

#[tokio::test]
async fn an_unknown_request_asked_while_recording_is_behind_is_not_retired() {
    let rig = Rig::open().await;
    let shared = workspace(1);
    let session = rig.add_session("behind", Some(&shared)).await;
    let sender = driver(person(2), &shared);
    let unknown = rig.new_request_id();
    fall_behind(&rig, &session).await;

    for _ in 0..3 {
        let answer = rig.status(&sender, &session, &unknown).await;
        assert!(
            matches!(
                answer,
                RequestStatusResponse::Answered {
                    outcome: RequestStatusOutcome::CannotTellYet,
                    ..
                }
            ),
            "the log cannot be read to its confirmed end, so nothing is final (R62): {answer:?}"
        );
    }
    assert_eq!(
        rig.writer
            .receipt(&session.key, unknown.as_str())
            .await
            .expect("receipt"),
        None,
        "the unknown id was not retired"
    );

    // Recording recovers: a prompt refused as behind records its refusal, the next save that
    // succeeds.
    let other = rig.new_request_id();
    let refused = rig
        .ending(&sender, rig.command(&session, &other, auto("while behind")))
        .await;
    assert!(
        matches!(
            refused,
            CommandEnding::Refused {
                reason: CommandRefusalCode::RecordingBehind,
                ..
            }
        ),
        "{refused:?}"
    );
    assert!(!rig.writer.recording_health(&session.key).is_behind());
    let ending = rig
        .ending(&sender, rig.command(&session, &unknown, auto("now")))
        .await;
    assert!(
        matches!(ending, CommandEnding::Started { .. }),
        "the same id is still a new request once recording is current: {ending:?}"
    );
    assert_eq!(rig.agent.prompt_calls_for(&unknown), 1);
}
