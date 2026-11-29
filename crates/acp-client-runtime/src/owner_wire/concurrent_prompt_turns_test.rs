//! Oracle: D83/D87 and the Antigravity real-session record
//! (e-antigravity-real-session.md, steering timeline): a second
//! `session/prompt` during a running tool makes the agent settle the first
//! prompt RPC with `end_turn` while the tool runs on; the second RPC settles
//! the combined answer. The turn must end once, with that last reply, and the
//! steer must be reported injected. With no turn running, nothing is sent.

use super::*;
use crate::owner_wire::output_stop_tests::ReplyRecorder;
use hegel::generators as gs;
use provider_session_machines::{
    SessionGeneration,
    session_owner::{AuthorizationTarget, OwnerIncarnation, PromptCompletion},
};
use session_event_model::StopReason;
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
    let authorization = authorization(turn, AuthorizationTarget::NewTurn);
    let (sender, receiver) = oneshot::channel();
    let terminal = PromptTerminal::new(
        turn.key.1,
        false,
        authorization.clone(),
        Some(Ok(reply)),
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

fn turn_finished(authorization: DispatchAuthorization, stop_reason: StopReason) -> WorkReply {
    WorkReply::Dispatch(DispatchResult::PromptFinished {
        authorization,
        outcome: WireOutcome::Confirmed(PromptCompletion {
            stop_reason,
            local_cause: None,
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

/// One step a turn's RPCs can take, in any order the wire may produce.
#[derive(Clone, Copy, Debug)]
enum Step {
    Steer,
    SettlePrimary,
    /// Settle the outstanding steer at this index, if any.
    SettleSteer(usize),
}

/// Property: in any order of steers and settlements, every admitted steer
/// receives exactly one outcome, the turn ends exactly once, and it ends with
/// the reply of the last RPC to settle; no steer is admitted once all of the
/// turn's RPCs have settled.
#[hegel::test]
fn every_steer_gets_one_outcome_and_the_turn_ends_once_with_the_last_reply(case: hegel::TestCase) {
    let steps: Vec<Step> = (0..case.draw(gs::integers::<u8>().min_value(1).max_value(12)))
        .map(|_| match case.draw(gs::integers::<u8>().max_value(2)) {
            0 => Step::Steer,
            1 => Step::SettlePrimary,
            _ => Step::SettleSteer(case.draw(gs::integers::<usize>().max_value(4))),
        })
        .collect();
    let turns = ConcurrentPromptTurns::default();
    let turn = turn();
    turns.primary_sent(turn.key);
    let (terminal, primary_authorization, mut turn_reply) = primary(&turn, stop("end_turn"));
    let mut terminal = Some(terminal);
    let mut outstanding = Vec::new();
    let mut steer_replies = Vec::new();
    let mut last_reply = None;
    let mut primary_outstanding = true;
    let mut ended = false;
    let reasons = ["end_turn", "max_tokens", "cancelled"];
    for (index, step) in steps.into_iter().enumerate() {
        let running = primary_outstanding || !outstanding.is_empty();
        match step {
            Step::Steer => match steer(&turns, &turn) {
                Ok((ticket, _, reply)) => {
                    assert!(running, "admitted a steer after the turn ended");
                    outstanding.push(ticket);
                    steer_replies.push(reply);
                }
                Err(()) => assert!(!running, "refused a steer into a running turn"),
            },
            Step::SettlePrimary => {
                let Some(terminal) = terminal.take() else {
                    continue;
                };
                primary_outstanding = false;
                if let Some((terminal, reader)) =
                    turns.primary_settled(turn.key, terminal, reader_none())
                {
                    assert!(outstanding.is_empty());
                    terminal.route(reader);
                    ended = true;
                    last_reply = Some("end_turn");
                } else {
                    assert!(!outstanding.is_empty());
                }
            }
            Step::SettleSteer(position) => {
                if outstanding.is_empty() {
                    continue;
                }
                let ticket = outstanding.remove(position % outstanding.len());
                let reason = reasons[index % reasons.len()];
                let released = turns.steer_ended(ticket, SteerRpcEnd::Replied(Ok(stop(reason))));
                if released.is_some() {
                    assert!(!primary_outstanding && outstanding.is_empty());
                    ended = true;
                    last_reply = Some(reason);
                }
                route(released);
            }
        }
    }
    // Settle whatever is still outstanding, primary first, as the wire would.
    if let Some(terminal) = terminal.take()
        && let Some((terminal, reader)) = turns.primary_settled(turn.key, terminal, reader_none())
    {
        terminal.route(reader);
        ended = true;
        last_reply = Some("end_turn");
    }
    while let Some(ticket) = outstanding.pop() {
        let released = turns.steer_ended(ticket, SteerRpcEnd::Replied(Ok(stop("max_tokens"))));
        if released.is_some() {
            ended = true;
            last_reply = Some("max_tokens");
        }
        route(released);
    }

    assert!(ended, "the turn must end once every RPC settled");
    let expected = match last_reply {
        Some("max_tokens") => StopReason::MaxTokens,
        Some("cancelled") => StopReason::Cancelled,
        _ => StopReason::EndTurn,
    };
    assert_eq!(
        turn_reply.try_recv(),
        Ok(turn_finished(primary_authorization, expected))
    );
    for mut reply in steer_replies {
        assert!(
            matches!(
                reply.try_recv(),
                Ok(WorkReply::Dispatch(DispatchResult::SteerFinished {
                    outcome: WireOutcome::Confirmed(()),
                    ..
                }))
            ),
            "every admitted steer is reported injected exactly once"
        );
    }
}

fn reader_none() -> Option<PromptTerminalSender> {
    None
}
