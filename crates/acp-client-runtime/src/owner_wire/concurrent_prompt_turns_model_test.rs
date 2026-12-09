//! Model property for the concurrent prompt turn ledger: any order of steers and settlements,
//! with every way a steer RPC can end (an ordinary or `cancelled` reply, a definite refusal,
//! another error, or a lost connection).

use super::*;
use hegel::generators as gs;
use provider_session_machines::session_owner::ProviderWireFailureKind;

/// One step a turn's RPCs can take, in any order the wire may produce.
#[derive(Clone, Copy, Debug)]
enum Step {
    Steer,
    SettlePrimary,
    /// Settle the outstanding steer at this index, if any, with this end.
    SettleSteer(usize, SteerEnd),
}

/// How one steer RPC ends on the wire.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SteerEnd {
    /// The agent replied with this stop reason.
    Reply(&'static str),
    /// The agent refused the prompt outright: it took nothing in.
    Refused,
    /// The agent answered with another error.
    Failed,
    /// The connection ended before a usable reply.
    Lost,
}

impl SteerEnd {
    fn wire(self) -> SteerRpcEnd {
        match self {
            Self::Reply(reason) => SteerRpcEnd::Replied(Ok(stop(reason))),
            Self::Refused => SteerRpcEnd::Replied(Err(Error::method_not_found())),
            Self::Failed => SteerRpcEnd::Replied(Err(Error::internal_error())),
            Self::Lost => SteerRpcEnd::ConnectionLost,
        }
    }

    /// The steer's own outcome when nothing earlier confirmed it.
    fn own_outcome(self) -> Expected {
        match self {
            Self::Reply("cancelled") | Self::Failed | Self::Lost => Expected::Unknown,
            Self::Reply(_) => Expected::Confirmed,
            Self::Refused => Expected::Refused,
        }
    }

    /// Only an ordinary reply hands the turn to the steers sent after it.
    fn hands_over(self) -> bool {
        matches!(self, Self::Reply(reason) if reason != "cancelled")
    }
}

const STOP_REASONS: [&str; 3] = ["end_turn", "max_tokens", "cancelled"];

fn draw_steer_end(case: &hegel::TestCase) -> SteerEnd {
    match case.draw(gs::integers::<u8>().max_value(5)) {
        0..=2 => SteerEnd::Reply(STOP_REASONS[case.draw(gs::integers::<usize>().max_value(2))]),
        3 => SteerEnd::Refused,
        4 => SteerEnd::Failed,
        _ => SteerEnd::Lost,
    }
}

/// The outcome the rules give one admitted steer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Expected {
    Pending,
    Confirmed,
    Unknown,
    Refused,
}

/// How the turn ends once its last RPC settled.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum TurnEnd {
    Finished(&'static str),
    /// The RPC carrying the turn failed: the turn ends with its error.
    Failed,
    ConnectionLost,
}

/// The model of the turn's RPCs and of the outcome each steer must get.
struct TurnModel {
    primary_reason: &'static str,
    primary_outstanding: bool,
    connection_lost: bool,
    /// (ticket, sequence) of each outstanding steer.
    outstanding: Vec<(SteerTicket, usize)>,
    /// Steers still on the wire after the connection was lost.
    orphaned: Vec<SteerTicket>,
    expected: Vec<Expected>,
    ended: Option<TurnEnd>,
}

impl TurnModel {
    fn running(&self) -> bool {
        !self.connection_lost && (self.primary_outstanding || !self.outstanding.is_empty())
    }

    /// Confirms each awaiting steer sent after `after` (every one, for the prompt).
    fn hand_over(&mut self, after: Option<usize>) {
        for (_, sequence) in &self.outstanding {
            if after.is_none_or(|after| *sequence > after)
                && self.expected[*sequence] == Expected::Pending
            {
                self.expected[*sequence] = Expected::Confirmed;
            }
        }
    }

    fn end(&mut self, end: TurnEnd) {
        assert_eq!(self.ended, None, "the turn ended twice");
        self.ended = Some(end);
    }

    fn settle_primary(
        &mut self,
        turns: &ConcurrentPromptTurns,
        turn: &Turn,
        terminal: PromptTerminal,
    ) {
        self.primary_outstanding = false;
        if self.connection_lost {
            // The prompt RPC shares the lost connection, as the owner output reports it.
            turns.primary_lost(turn.key);
            terminal.connection_lost();
            self.end(TurnEnd::ConnectionLost);
            return;
        }
        if self.primary_reason != "cancelled" {
            self.hand_over(None);
        }
        if let Some((terminal, reader)) = turns.primary_settled(turn.key, terminal, None) {
            assert!(self.outstanding.is_empty());
            terminal.route(reader);
            self.end(TurnEnd::Finished(self.primary_reason));
        } else {
            assert!(
                !self.outstanding.is_empty(),
                "only an outstanding steer defers the end"
            );
        }
    }

    fn settle_steer(&mut self, turns: &ConcurrentPromptTurns, position: usize, end: SteerEnd) {
        let (ticket, sequence) = self.outstanding.remove(position % self.outstanding.len());
        if self.expected[sequence] == Expected::Pending {
            self.expected[sequence] = end.own_outcome();
        }
        let released = turns.steer_ended(ticket, end.wire());
        if end == SteerEnd::Lost {
            self.connection_lost = true;
            for (ticket, sequence) in self.outstanding.drain(..) {
                if self.expected[sequence] == Expected::Pending {
                    self.expected[sequence] = Expected::Unknown;
                }
                self.orphaned.push(ticket);
            }
            assert_eq!(released.is_some(), !self.primary_outstanding, "{end:?}");
            if released.is_some() {
                self.end(TurnEnd::ConnectionLost);
            }
        } else if !self.outstanding.is_empty() {
            if end.hands_over() {
                self.hand_over(Some(sequence));
            }
            assert!(
                released.is_none(),
                "an outstanding steer still carries the turn"
            );
        } else if !self.primary_outstanding {
            assert!(released.is_some(), "the last RPC to settle ends the turn");
            self.end(match end {
                SteerEnd::Reply(reason) => TurnEnd::Finished(reason),
                // A refused steer took nothing in: the prompt's reply stands.
                SteerEnd::Refused => TurnEnd::Finished(self.primary_reason),
                SteerEnd::Failed => TurnEnd::Failed,
                // Taken by the first branch; a lost carrier ends the turn lost.
                SteerEnd::Lost => TurnEnd::ConnectionLost,
            });
        } else {
            assert!(released.is_none(), "the prompt is still outstanding");
        }
        route(released);
    }
}

fn stop_reason(reason: &str) -> StopReason {
    match reason {
        "max_tokens" => StopReason::MaxTokens,
        "cancelled" => StopReason::Cancelled,
        _ => StopReason::EndTurn,
    }
}

/// What the campaign actually exercised, counted only from cases whose assertions all passed.
#[derive(Debug, Default)]
struct CampaignReach {
    /// Generated steer settlements, by how the steer RPC ended.
    replied: usize,
    cancelled: usize,
    refused: usize,
    failed: usize,
    connection_lost: usize,
    /// How the turn itself ended.
    turn_finished: usize,
    turn_failed: usize,
    turn_lost: usize,
}

impl CampaignReach {
    fn record(&mut self, settled: &[SteerEnd], ended: TurnEnd) {
        for end in settled {
            match end {
                SteerEnd::Reply("cancelled") => self.cancelled += 1,
                SteerEnd::Reply(_) => self.replied += 1,
                SteerEnd::Refused => self.refused += 1,
                SteerEnd::Failed => self.failed += 1,
                SteerEnd::Lost => self.connection_lost += 1,
            }
        }
        match ended {
            TurnEnd::Finished(_) => self.turn_finished += 1,
            TurnEnd::Failed => self.turn_failed += 1,
            TurnEnd::ConnectionLost => self.turn_lost += 1,
        }
    }
}

/// The JSON-RPC internal error code `Error::internal_error()` carries.
const INTERNAL_ERROR_CODE: i64 = -32_603;

/// Property: in any order of steers and settlements, with every way a steer RPC can end, each
/// admitted steer receives exactly one outcome, the one the rules give it: confirmed when an
/// earlier RPC handed the turn over while it was outstanding or its own reply is ordinary,
/// refused when the agent refused it, unknown otherwise; the turn ends exactly once, with the
/// last RPC's reply, its error, or the lost connection; and no steer is admitted once all of
/// the turn's RPCs settled or the connection was lost. The campaign must actually settle a
/// steer each way and end a turn each way.
#[test]
fn every_steer_gets_the_outcome_the_rules_give_and_the_turn_ends_once() {
    let mut reach = CampaignReach::default();
    hegel::Hegel::new(|case: hegel::TestCase| {
        let (settled, ended) = check_generated_turn(&case);
        reach.record(&settled, ended);
    })
    // A failing carrier needs a settled prompt, an outstanding steer and an error as the last
    // RPC: about one case in a hundred, so 2000 cases reach it about twenty times.
    .settings(hegel::Settings::new().test_cases(2000))
    .run();

    eprintln!("concurrent prompt turn reach: {reach:?}");
    assert!(reach.replied > 0, "{reach:?}");
    assert!(reach.cancelled > 0, "{reach:?}");
    assert!(reach.refused > 0, "{reach:?}");
    assert!(reach.failed > 0, "{reach:?}");
    assert!(reach.connection_lost > 0, "{reach:?}");
    assert!(reach.turn_finished > 0, "{reach:?}");
    assert!(reach.turn_failed > 0, "{reach:?}");
    assert!(reach.turn_lost > 0, "{reach:?}");
}

/// Runs one generated history and checks every outcome; returns the steer ends it actually
/// settled from the generated steps and how the turn ended, once every assertion has passed.
fn check_generated_turn(case: &hegel::TestCase) -> (Vec<SteerEnd>, TurnEnd) {
    let steps: Vec<Step> = (0..case.draw(gs::integers::<u8>().min_value(1).max_value(12)))
        .map(|_| match case.draw(gs::integers::<u8>().max_value(2)) {
            0 => Step::Steer,
            1 => Step::SettlePrimary,
            _ => Step::SettleSteer(
                case.draw(gs::integers::<usize>().max_value(4)),
                draw_steer_end(case),
            ),
        })
        .collect();
    let primary_reason = if case.draw(gs::booleans()) {
        "end_turn"
    } else {
        "cancelled"
    };
    let turns = ConcurrentPromptTurns::default();
    let turn = turn();
    turns.primary_sent(turn.key);
    let (terminal, primary_authorization, mut turn_reply) = primary(&turn, stop(primary_reason));
    let mut terminal = Some(terminal);
    let mut model = TurnModel {
        primary_reason,
        primary_outstanding: true,
        connection_lost: false,
        outstanding: Vec::new(),
        orphaned: Vec::new(),
        expected: Vec::new(),
        ended: None,
    };
    let mut receivers = Vec::new();
    let mut settled = Vec::new();
    for step in steps {
        match step {
            Step::Steer => match steer(&turns, &turn) {
                Ok((ticket, _, reply)) => {
                    assert!(model.running(), "admitted a steer after the turn ended");
                    model.outstanding.push((ticket, model.expected.len()));
                    model.expected.push(Expected::Pending);
                    receivers.push(reply);
                }
                Err(()) => assert!(!model.running(), "refused a steer into a running turn"),
            },
            Step::SettlePrimary => {
                if let Some(terminal) = terminal.take() {
                    model.settle_primary(&turns, &turn, terminal);
                }
            }
            Step::SettleSteer(position, end) => {
                if !model.outstanding.is_empty() {
                    model.settle_steer(&turns, position, end);
                    settled.push(end);
                }
            }
        }
    }
    if let Some(terminal) = terminal.take() {
        model.settle_primary(&turns, &turn, terminal);
    }
    while !model.outstanding.is_empty() {
        let last = model.outstanding.len() - 1;
        model.settle_steer(&turns, last, SteerEnd::Reply("max_tokens"));
    }
    // Steers orphaned by the lost connection end with it too, and change nothing.
    for ticket in std::mem::take(&mut model.orphaned) {
        assert!(
            turns
                .steer_ended(ticket, SteerRpcEnd::ConnectionLost)
                .is_none()
        );
    }

    let ended = turn_reply.try_recv();
    let Some(turn_end) = model.ended else {
        panic!("the turn must end once every RPC settled");
    };
    match turn_end {
        TurnEnd::Finished(reason) => assert_eq!(
            ended,
            Ok(turn_finished(primary_authorization, stop_reason(reason)))
        ),
        // The carrying RPC's internal error fails the turn under the prompt's own
        // authorization, as a rejection with that error's code; only the correlation ID the
        // error log mints varies.
        TurnEnd::Failed => {
            let Ok(WorkReply::Dispatch(DispatchResult::PromptFailed {
                authorization,
                failure,
            })) = ended
            else {
                panic!("a failed carrying RPC fails the turn: {ended:?}");
            };
            assert_eq!(authorization, primary_authorization);
            assert_eq!(
                (failure.kind, failure.code),
                (ProviderWireFailureKind::Rejected, INTERNAL_ERROR_CODE)
            );
        }
        TurnEnd::ConnectionLost => assert_eq!(ended, Ok(WorkReply::ConnectionLost)),
    }
    assert!(turn_reply.try_recv().is_err(), "the turn ended twice");
    for (sequence, mut reply) in receivers.into_iter().enumerate() {
        let outcome = match reply.try_recv() {
            Ok(WorkReply::Dispatch(DispatchResult::SteerFinished { outcome, .. })) => outcome,
            other => panic!("steer {sequence} got {other:?}"),
        };
        let wanted = match model.expected[sequence] {
            Expected::Confirmed => WireOutcome::Confirmed(()),
            Expected::Unknown => WireOutcome::Unknown,
            Expected::Refused => WireOutcome::Refused,
            Expected::Pending => panic!("steer {sequence} left pending in the model"),
        };
        assert_eq!(outcome, wanted, "steer {sequence}");
        assert!(
            reply.try_recv().is_err(),
            "steer {sequence} got a second outcome"
        );
    }
    (settled, turn_end)
}
