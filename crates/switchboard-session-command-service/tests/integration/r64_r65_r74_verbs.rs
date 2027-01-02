//! R64, R65, R73, R74, R61: an explicit start acts only on the idle state it names, an explicit
//! steer only into the named running turn, `auto` on whatever is current; none is ever queued
//! unless asked, and what the agent really did is what is reported.

use std::time::Duration;

use switchboard_session_calls::{CommandEnding, RequestStanding, RequestStatusOutcome};
use switchboard_session_command_service::RestoreOutcome;
use switchboard_session_payloads::CommandRefusalCode;

use crate::support::command_rig::{
    Rig, TestSession, auto, driver, person, start, steer, turn, workspace,
};
use crate::support::made_up_agent::{AgentCall, Placement};

async fn rig_with_session(name: &str) -> (Rig, TestSession) {
    let rig = Rig::open().await;
    let session = rig.add_session(name, Some(&workspace(1))).await;
    (rig, session)
}

fn refused_for(answer: &CommandEnding) -> Option<CommandRefusalCode> {
    match answer {
        CommandEnding::Refused { reason, .. } => Some(*reason),
        _ => None,
    }
}

#[tokio::test]
async fn an_explicit_start_on_the_idle_state_it_names_starts_a_turn() {
    let (rig, session) = rig_with_session("start").await;
    let sender = driver(person(1), &workspace(1));
    let id = rig.new_request_id();
    let expected = rig.idle_state(&session).await;

    let answer = rig
        .ending(&sender, rig.command(&session, &id, start("go", expected)))
        .await;

    let CommandEnding::Started { turn_id, .. } = answer else {
        panic!("expected a start, got {answer:?}");
    };
    assert_eq!(rig.agent.running(), Some(turn_id));
    assert_eq!(rig.agent.prompt_calls_for(&id), 1);
}

#[tokio::test]
async fn an_explicit_start_after_idle_then_a_turn_then_idle_is_refused_as_changed() {
    let (rig, session) = rig_with_session("changed").await;
    let sender = driver(person(1), &workspace(1));
    let seen = rig.idle_state(&session).await;
    rig.ending(
        &sender,
        rig.command(&session, &rig.new_request_id(), auto("between")),
    )
    .await;
    rig.end_turn(&session).await;
    let calls_before = rig.agent.call_count();
    let id = rig.new_request_id();

    let answer = rig
        .ending(&sender, rig.command(&session, &id, start("stale", seen)))
        .await;

    assert_eq!(
        refused_for(&answer),
        Some(CommandRefusalCode::SessionStateChanged)
    );
    assert_eq!(
        rig.agent.call_count(),
        calls_before,
        "nothing reached the agent"
    );
    assert!(rig.waiting(&session).await.is_empty(), "never queued");
}

#[tokio::test]
async fn an_explicit_start_naming_a_state_older_than_a21_or_a_running_turn_is_refused() {
    let (rig, session) = rig_with_session("old").await;
    let sender = driver(person(1), &workspace(1));
    let seen = rig.idle_state(&session).await;
    rig.clock.advance(Duration::from_secs(31)).expect("advance");

    let expired = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), start("late", seen)),
        )
        .await;
    rig.agent.begin_turn(turn("other-screen"));
    let fresh = rig.idle_state(&session).await;
    let running = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), start("busy", fresh)),
        )
        .await;

    assert_eq!(
        refused_for(&expired),
        Some(CommandRefusalCode::StateExpired)
    );
    assert_eq!(refused_for(&running), Some(CommandRefusalCode::TurnRunning));
    assert_eq!(rig.agent.call_count(), 0);
}

#[tokio::test]
async fn an_unloaded_session_is_restored_for_a_start_and_refused_when_not_exact() {
    let (rig, session) = rig_with_session("unloaded").await;
    let sender = driver(person(1), &workspace(1));
    rig.agent.set_loaded(false);
    rig.agent
        .set_restore(RestoreOutcome::NotExact { detail: None });

    let refused = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), auto("restore me")),
        )
        .await;
    rig.agent.set_restore(RestoreOutcome::Restored);
    let started = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), auto("restored")),
        )
        .await;

    assert_eq!(
        refused_for(&refused),
        Some(CommandRefusalCode::HistoryNotRestored)
    );
    assert!(
        matches!(started, CommandEnding::Started { .. }),
        "{started:?}"
    );
    let calls = rig.agent.calls();
    assert!(
        matches!(
            calls.as_slice(),
            [
                AgentCall::Restore,
                AgentCall::Restore,
                AgentCall::Start { .. }
            ]
        ),
        "{calls:?}"
    );
}

#[tokio::test]
async fn a_steer_goes_only_into_the_named_running_turn_and_otherwise_is_refused_never_queued() {
    let (rig, session) = rig_with_session("steer").await;
    let sender = driver(person(1), &workspace(1));
    let first = turn("turn-first");
    let newer = turn("turn-newer");

    let none_running = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), steer("x", &first)),
        )
        .await;
    rig.agent.begin_turn(first.clone());
    let into_named = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), steer("y", &first)),
        )
        .await;
    rig.end_turn(&session).await;
    rig.agent.begin_turn(newer.clone());
    let calls_before = rig.agent.call_count();
    let to_ended = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), steer("z", &first)),
        )
        .await;

    assert_eq!(
        refused_for(&none_running),
        Some(CommandRefusalCode::NoRunningTurn)
    );
    assert!(
        matches!(&into_named, CommandEnding::Steered { turn_id, .. } if *turn_id == first),
        "{into_named:?}"
    );
    assert_eq!(refused_for(&to_ended), Some(CommandRefusalCode::TurnEnded));
    assert_eq!(
        rig.agent.call_count(),
        calls_before,
        "the newer turn is untouched"
    );
    assert_eq!(rig.agent.running(), Some(newer));
    assert!(
        rig.waiting(&session).await.is_empty(),
        "no steer is ever queued"
    );
}

#[tokio::test]
async fn a_steer_or_auto_on_an_agent_that_cannot_steer_is_refused_and_never_queued() {
    let (rig, session) = rig_with_session("no-steer").await;
    let sender = driver(person(1), &workspace(1));
    rig.agent.set_capabilities(false, false);
    let running = turn("turn-running");
    rig.agent.begin_turn(running.clone());

    let explicit = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), steer("a", &running)),
        )
        .await;
    let automatic = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), auto("b")),
        )
        .await;

    assert_eq!(
        refused_for(&explicit),
        Some(CommandRefusalCode::SteerUnsupported)
    );
    assert_eq!(
        refused_for(&automatic),
        Some(CommandRefusalCode::SteerUnsupported)
    );
    assert_eq!(rig.agent.call_count(), 0);
    assert!(
        rig.waiting(&session).await.is_empty(),
        "never queued silently"
    );
}

#[tokio::test]
async fn auto_starts_on_idle_and_steers_whatever_turn_runs_when_it_arrives() {
    let (rig, session) = rig_with_session("auto").await;
    let sender = driver(person(1), &workspace(1));

    let started = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), auto("one")),
        )
        .await;
    let CommandEnding::Started { turn_id: first, .. } = started else {
        panic!("expected a start, got {started:?}");
    };
    rig.end_turn(&session).await;
    let newer = turn("turn-begun-between");
    rig.agent.begin_turn(newer.clone());
    let steered = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), auto("two")),
        )
        .await;

    assert!(
        matches!(&steered, CommandEnding::Steered { turn_id, .. } if *turn_id == newer),
        "auto goes into the turn running at arrival, not {first:?}: {steered:?}"
    );
}

#[tokio::test]
async fn a_steer_the_agent_answers_with_a_new_turn_is_reported_as_the_start_it_was() {
    let (rig, session) = rig_with_session("substitute").await;
    let sender = driver(person(1), &workspace(1));
    let named = turn("turn-named");
    let substitute = turn("turn-substitute");
    rig.agent.begin_turn(named.clone());
    rig.agent.set_steer_starts(Some(substitute.clone()));

    let answer = rig
        .ending(
            &sender,
            rig.command(&session, &rig.new_request_id(), steer("w", &named)),
        )
        .await;

    assert!(
        matches!(&answer, CommandEnding::Started { turn_id, .. } if *turn_id == substitute),
        "never reported as a steer: {answer:?}"
    );
}

#[tokio::test]
async fn an_agent_refusal_is_recorded_before_effect_and_a_lost_answer_is_may_have_happened() {
    let (rig, session) = rig_with_session("outcomes").await;
    let sender = driver(person(1), &workspace(1));
    rig.agent
        .set_placement(Placement::Refuse(CommandRefusalCode::ContentUnsupported));
    let refused_id = rig.new_request_id();
    let refused = rig
        .ending(&sender, rig.command(&session, &refused_id, auto("r")))
        .await;
    rig.agent.set_placement(Placement::Lost);
    let lost_id = rig.new_request_id();
    let lost_request = rig.command(&session, &lost_id, auto("l"));

    let lost = rig.ending(&sender, lost_request.clone()).await;
    let again = rig.ending(&sender, lost_request).await;

    assert_eq!(
        refused_for(&refused),
        Some(CommandRefusalCode::ContentUnsupported)
    );
    assert!(matches!(
        rig.outcome(&sender, &session, &refused_id).await,
        RequestStatusOutcome::OnRecord {
            standing: RequestStanding::FailedBeforeEffect,
            ..
        }
    ));
    assert!(
        matches!(lost, CommandEnding::MayHaveHappened { .. }),
        "{lost:?}"
    );
    assert_eq!(again, lost, "the saved answer, never a resend");
    assert_eq!(rig.agent.prompt_calls_for(&lost_id), 1);
    assert!(matches!(
        rig.outcome(&sender, &session, &lost_id).await,
        RequestStatusOutcome::OnRecord {
            standing: RequestStanding::MayHaveHappened,
            ..
        }
    ));
}
