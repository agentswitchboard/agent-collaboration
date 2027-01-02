//! Oracle: D83/D87 and the Antigravity real-session record
//! (e-antigravity-real-session.md, steering timeline): a second
//! `session/prompt` during a running tool makes the agent settle the first
//! prompt RPC with `end_turn` while the tool runs on; the second RPC settles
//! the combined answer. The turn must end once, with that last reply, and the
//! steer must be reported injected. With no turn running, nothing is sent.

use super::*;
use crate::owner_wire::output_stop_tests::ReplyRecorder;
use provider_session_machines::{
    SessionGeneration,
    session_owner::{AuthorizationTarget, OwnerIncarnation, PromptCompletion},
};
use session_event_model::{LocalCause, StopReason};
use switchboard_harness_contracts::InputId;
use tokio::sync::oneshot;
use uuid::Uuid;

struct Turn {
    key: TurnKey,
    incarnation: OwnerIncarnation,
}

fn turn() -> Turn {
    let incarnation = OwnerIncarnation(Uuid::now_v7());
    let run = TransportRun {
        incarnation,
        generation: SessionGeneration::from_number(1),
    };
    Turn {
        key: (run, TurnId(Uuid::now_v7())),
        incarnation,
    }
}

fn authorization(turn: &Turn, target: AuthorizationTarget) -> DispatchAuthorization {
    DispatchAuthorization {
        incarnation: turn.incarnation,
        run: SessionGeneration::from_number(1),
        input_id: InputId::generate(),
        authorization_seq: 1,
        target,
    }
}

fn stop(reason: &str) -> serde_json::Value {
    serde_json::json!({ "stopReason": reason })
}

/// The turn's prompt terminal and the receiver its turn outcome reaches.
fn primary(
    turn: &Turn,
    reply: serde_json::Value,
) -> (
    PromptTerminal,
    DispatchAuthorization,
    oneshot::Receiver<WorkReply>,
) {
    primary_replying(turn, Ok(reply))
}

/// The turn's prompt terminal holding `reply`, and its outcome receiver.
fn primary_replying(
    turn: &Turn,
    reply: Result<serde_json::Value, Error>,
) -> (
    PromptTerminal,
    DispatchAuthorization,
    oneshot::Receiver<WorkReply>,
) {
    let authorization = authorization(turn, AuthorizationTarget::NewTurn);
    let (sender, receiver) = oneshot::channel();
    let terminal = PromptTerminal::new(
        turn.key.1,
        false,
        authorization.clone(),
        Some(reply),
        Box::new(ReplyRecorder(sender)),
    );
    (terminal, authorization, receiver)
}

/// Admits one steer; returns its ticket, authorization and outcome receiver.
fn steer(
    turns: &ConcurrentPromptTurns,
    turn: &Turn,
) -> Result<
    (
        SteerTicket,
        DispatchAuthorization,
        oneshot::Receiver<WorkReply>,
    ),
    (),
> {
    let authorization = authorization(turn, AuthorizationTarget::ExistingTurn { turn: turn.key.1 });
    let (sender, receiver) = oneshot::channel();
    turns
        .admit_steer(
            turn.key,
            authorization.clone(),
            Box::new(ReplyRecorder(sender)),
        )
        .map(|ticket| (ticket, authorization, receiver))
        .map_err(|_| ())
}

fn steer_outcome(authorization: DispatchAuthorization, outcome: WireOutcome<()>) -> WorkReply {
    WorkReply::Dispatch(DispatchResult::SteerFinished {
        authorization,
        outcome,
    })
}

/// The turn's own end. These turns have no reader, so the missing reply text is named (T-0169).
fn turn_finished(authorization: DispatchAuthorization, stop_reason: StopReason) -> WorkReply {
    WorkReply::Dispatch(DispatchResult::PromptFinished {
        authorization,
        outcome: WireOutcome::Confirmed(PromptCompletion {
            turn_usage: None,
            stop_reason,
            local_cause: Some(LocalCause::Other("outputNotCaptured".to_owned())),
            response: String::new(),
        }),
    })
}

fn route(released: Option<ReleasedTerminal>) {
    match released {
        Some(ReleasedTerminal::Route { terminal, reader }) => terminal.route(reader),
        Some(ReleasedTerminal::ConnectionLost(terminal)) => terminal.connection_lost(),
        None => {}
    }
}

#[test]
fn an_early_primary_settle_confirms_the_steer_and_the_turn_ends_with_the_steer_reply() {
    // Arrange
    let turns = ConcurrentPromptTurns::default();
    let turn = turn();
    turns.primary_sent(turn.key);
    let (ticket, steer_authorization, mut steer_reply) = steer(&turns, &turn).expect("running");
    let (terminal, primary_authorization, mut turn_reply) = primary(&turn, stop("end_turn"));

    // Act: the agent settles the first prompt at once, as Antigravity does.
    let routed_now = turns.primary_settled(turn.key, terminal, None);

    // Assert: the steer is injected; the turn is still running.
    assert!(
        routed_now.is_none(),
        "the turn must not end on the early settle"
    );
    assert_eq!(
        steer_reply.try_recv(),
        Ok(steer_outcome(
            steer_authorization,
            WireOutcome::Confirmed(())
        ))
    );
    assert!(turn_reply.try_recv().is_err(), "the turn has not ended yet");

    // Act: the steer RPC settles the combined answer.
    route(turns.steer_ended(ticket, SteerRpcEnd::Replied(Ok(stop("max_tokens")))));

    // Assert: the turn ends once, with the last RPC's reply.
    assert_eq!(
        turn_reply.try_recv(),
        Ok(turn_finished(primary_authorization, StopReason::MaxTokens))
    );
}

#[test]
fn a_steer_after_the_turn_ended_on_the_wire_is_not_admitted() {
    let turns = ConcurrentPromptTurns::default();
    let turn = turn();
    turns.primary_sent(turn.key);
    let (terminal, _, _turn_reply) = primary(&turn, stop("end_turn"));
    let routed = turns.primary_settled(turn.key, terminal, None);

    let admitted = steer(&turns, &turn);

    assert!(routed.is_some(), "a turn with no steer ends at once");
    assert!(admitted.is_err(), "nothing may be sent once the turn ended");
}

#[test]
fn a_steer_for_a_turn_never_sent_is_not_admitted() {
    let turns = ConcurrentPromptTurns::default();

    assert!(steer(&turns, &turn()).is_err());
}

#[test]
fn a_steer_settled_before_its_primary_leaves_the_primary_to_end_the_turn() {
    // Arrange
    let turns = ConcurrentPromptTurns::default();
    let turn = turn();
    turns.primary_sent(turn.key);
    let (ticket, steer_authorization, mut steer_reply) = steer(&turns, &turn).expect("running");

    // Act
    let released = turns.steer_ended(ticket, SteerRpcEnd::Replied(Ok(stop("end_turn"))));
    let (terminal, _, _turn_reply) = primary(&turn, stop("end_turn"));
    let routed = turns.primary_settled(turn.key, terminal, None);

    // Assert
    assert!(released.is_none(), "the primary is still outstanding");
    assert_eq!(
        steer_reply.try_recv(),
        Ok(steer_outcome(
            steer_authorization,
            WireOutcome::Confirmed(())
        ))
    );
    assert!(routed.is_some(), "the primary ends the turn itself");
}

#[test]
fn an_agent_that_refuses_the_steer_prompt_leaves_the_turn_with_its_primary() {
    let turns = ConcurrentPromptTurns::default();
    let turn = turn();
    turns.primary_sent(turn.key);
    let (ticket, steer_authorization, mut steer_reply) = steer(&turns, &turn).expect("running");

    let released = turns.steer_ended(ticket, SteerRpcEnd::Replied(Err(Error::method_not_found())));

    assert!(released.is_none());
    assert_eq!(
        steer_reply.try_recv(),
        Ok(steer_outcome(steer_authorization, WireOutcome::Refused))
    );
}

#[test]
fn a_steer_to_an_agent_waiting_for_an_answer_is_neither_refused_nor_unknown() {
    // Arrange
    let turns = ConcurrentPromptTurns::default();
    let turn = turn();
    turns.primary_sent(turn.key);
    let (ticket, steer_authorization, mut steer_reply) = steer(&turns, &turn).expect("running");

    // Act
    let released = turns.steer_ended(ticket, SteerRpcEnd::WaitsForAnswer);

    // Assert: its sender can tell this from a refusal.
    assert!(released.is_none(), "the primary is still outstanding");
    assert_eq!(
        steer_reply.try_recv(),
        Ok(WorkReply::Dispatch(DispatchResult::SteerWaitsForAnswer(
            steer_authorization
        )))
    );
}

#[test]
fn a_steer_the_agent_cannot_take_yet_leaves_a_finished_turn_with_its_own_end() {
    // Arrange: the prompt was answered while the steer was still out.
    let turns = ConcurrentPromptTurns::default();
    let turn = turn();
    turns.primary_sent(turn.key);
    let (ticket, _, _steer_reply) = steer(&turns, &turn).expect("running");
    let (terminal, primary_authorization, mut turn_reply) = primary(&turn, stop("end_turn"));
    assert!(turns.primary_settled(turn.key, terminal, None).is_none());

    // Act
    route(turns.steer_ended(ticket, SteerRpcEnd::WaitsForAnswer));

    // Assert
    assert_eq!(
        turn_reply.try_recv(),
        Ok(turn_finished(primary_authorization, StopReason::EndTurn))
    );
}

#[test]
fn a_lost_connection_after_the_early_settle_ends_the_turn_unknown() {
    let turns = ConcurrentPromptTurns::default();
    let turn = turn();
    turns.primary_sent(turn.key);
    let (ticket, _, _steer_reply) = steer(&turns, &turn).expect("running");
    let (terminal, _, mut turn_reply) = primary(&turn, stop("end_turn"));
    assert!(turns.primary_settled(turn.key, terminal, None).is_none());

    route(turns.steer_ended(ticket, SteerRpcEnd::ConnectionLost));

    assert_eq!(turn_reply.try_recv(), Ok(WorkReply::ConnectionLost));
}

#[test]
fn a_lost_primary_settles_each_awaiting_steer_unknown() {
    let turns = ConcurrentPromptTurns::default();
    let turn = turn();
    turns.primary_sent(turn.key);
    let (_, steer_authorization, mut steer_reply) = steer(&turns, &turn).expect("running");

    turns.primary_lost(turn.key);

    assert_eq!(
        steer_reply.try_recv(),
        Ok(steer_outcome(steer_authorization, WireOutcome::Unknown))
    );
}

#[test]
fn a_primary_that_fails_or_is_cancelled_confirms_no_steer() {
    for reply in [Err(Error::internal_error()), Ok(stop("cancelled"))] {
        // Arrange
        let turns = ConcurrentPromptTurns::default();
        let turn = turn();
        turns.primary_sent(turn.key);
        let (ticket, steer_authorization, mut steer_reply) = steer(&turns, &turn).expect("running");
        let (terminal, _, _turn_reply) = primary_replying(&turn, reply);

        // Act
        let routed = turns.primary_settled(turn.key, terminal, None);
        let confirmed_by_primary = steer_reply.try_recv().is_ok();
        route(turns.steer_ended(ticket, SteerRpcEnd::Replied(Ok(stop("cancelled")))));

        // Assert: nothing was handed over; the cancelled steer is unknown.
        assert!(
            routed.is_none(),
            "the outstanding steer still carries the turn"
        );
        assert!(
            !confirmed_by_primary,
            "a failed or cancelled prompt confirms no steer"
        );
        assert_eq!(
            steer_reply.try_recv(),
            Ok(steer_outcome(steer_authorization, WireOutcome::Unknown))
        );
    }
}

#[test]
fn an_earlier_steer_that_fails_confirms_no_later_steer() {
    // Arrange
    let turns = ConcurrentPromptTurns::default();
    let turn = turn();
    turns.primary_sent(turn.key);
    let (first, _, mut first_reply) = steer(&turns, &turn).expect("running");
    let (second, second_authorization, mut second_reply) = steer(&turns, &turn).expect("running");

    // Act
    route(turns.steer_ended(first, SteerRpcEnd::Replied(Err(Error::internal_error()))));
    let second_confirmed_early = second_reply.try_recv().is_ok();
    route(turns.steer_ended(second, SteerRpcEnd::Replied(Ok(stop("end_turn")))));

    // Assert
    assert!(matches!(
        first_reply.try_recv(),
        Ok(WorkReply::Dispatch(DispatchResult::SteerFinished {
            outcome: WireOutcome::Unknown,
            ..
        }))
    ));
    assert!(!second_confirmed_early, "a failed steer hands nothing over");
    assert_eq!(
        second_reply.try_recv(),
        Ok(steer_outcome(
            second_authorization,
            WireOutcome::Confirmed(())
        ))
    );
}

#[test]
fn a_later_steer_is_confirmed_by_an_earlier_one_handing_over_but_not_the_reverse() {
    let turns = ConcurrentPromptTurns::default();
    let turn = turn();
    turns.primary_sent(turn.key);
    let (first, first_authorization, mut first_reply) = steer(&turns, &turn).expect("running");
    let (second, _, mut second_reply) = steer(&turns, &turn).expect("running");

    // The later steer settles first: it confirms itself, not the earlier one.
    route(turns.steer_ended(second, SteerRpcEnd::Replied(Ok(stop("end_turn")))));
    let first_confirmed_by_later = first_reply.try_recv().is_ok();
    route(turns.steer_ended(first, SteerRpcEnd::Replied(Ok(stop("cancelled")))));

    assert!(second_reply.try_recv().is_ok());
    assert!(
        !first_confirmed_by_later,
        "only later steers are handed the turn"
    );
    assert_eq!(
        first_reply.try_recv(),
        Ok(steer_outcome(first_authorization, WireOutcome::Unknown))
    );
}

#[test]
fn a_carrying_steer_that_fails_ends_the_turn_with_its_error() {
    // Arrange
    let turns = ConcurrentPromptTurns::default();
    let turn = turn();
    turns.primary_sent(turn.key);
    let (ticket, _, _steer_reply) = steer(&turns, &turn).expect("running");
    let (terminal, primary_authorization, mut turn_reply) = primary(&turn, stop("end_turn"));
    assert!(turns.primary_settled(turn.key, terminal, None).is_none());

    // Act
    route(turns.steer_ended(ticket, SteerRpcEnd::Replied(Err(Error::internal_error()))));

    // Assert: the turn does not end as an ordinary end_turn.
    let ended = turn_reply.try_recv().expect("the turn ended");
    assert_ne!(
        ended,
        turn_finished(primary_authorization, StopReason::EndTurn)
    );
    assert!(
        matches!(
            ended,
            WorkReply::Dispatch(
                DispatchResult::PromptFailed { .. }
                    | DispatchResult::PromptFinished {
                        outcome: WireOutcome::Unknown,
                        ..
                    }
            )
        ),
        "{ended:?}"
    );
}

#[path = "concurrent_prompt_turns_model_test.rs"]
mod model;
