//! The prompt RPCs of one running turn when a steer rides a second
//! `session/prompt` (D83, D87). An agent steered this way folds the later
//! prompt into the running turn and settles the earlier prompt RPC at once,
//! while its work goes on. So while any RPC of the turn is outstanding the turn
//! is still running: an RPC that settles while a later one is outstanding has
//! handed the turn over, which confirms each later steer as injected, and the
//! turn ends with the reply of the last RPC to settle.
//!
//! A steer is sent only while the turn's prompt or an earlier steer is still
//! outstanding here. Otherwise the turn has already ended on the wire and the
//! steer is refused before anything is sent, so nothing runs in its place.
//!
//! "Injected" here means handed over: ACP v1 gives no reply that says a later
//! prompt was merged into a running turn, and Antigravity sends none. The
//! only signal is the earlier RPC settling with an ordinary stop reason while
//! the later one is outstanding. A settle that is an error or `cancelled`
//! hands nothing over, so it confirms no steer; each such steer then takes
//! its outcome from its own reply.

use super::prompt_terminal::{PromptTerminal, PromptTerminalSender};
use crate::acp_transport::TransportRun;
use agent_client_protocol::Error;
use provider_session_machines::{
    session_owner::{DispatchAuthorization, DispatchResult, WireOutcome},
    session_turn_machine::TurnId,
};
use session_event_model::StopReason;
use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
};
use switchboard_harness_contracts::{ReservedWorkReply, WorkReply};

/// One turn of one run on this connection.
pub(super) type TurnKey = (TransportRun, TurnId);

/// The outstanding prompt RPCs of every turn the writer has sent a prompt for.
#[derive(Default)]
pub(super) struct ConcurrentPromptTurns {
    turns: Mutex<BTreeMap<TurnKey, TurnRpcs>>,
}

/// The claim on one admitted steer RPC, settled when its reply arrives.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct SteerTicket {
    key: TurnKey,
    sequence: u64,
}

/// What became of one steer RPC on the wire.
pub(super) enum SteerRpcEnd {
    /// The agent replied, with a prompt result or an error.
    Replied(Result<serde_json::Value, Error>),
    /// The agent took nothing in: it waits for the answer to one of its asks.
    WaitsForAnswer,
    /// The connection ended before a usable reply.
    ConnectionLost,
}

/// The turn's terminal, ready to finish the turn now.
pub(super) enum ReleasedTerminal {
    /// Finish with this terminal through its reader.
    Route {
        terminal: PromptTerminal,
        reader: Option<PromptTerminalSender>,
    },
    /// The connection ended: the turn's outcome is unknown.
    ConnectionLost(PromptTerminal),
}

struct TurnRpcs {
    primary: PrimaryRpc,
    steers: BTreeMap<u64, SteerConfirmation>,
    next_sequence: u64,
}

enum PrimaryRpc {
    Outstanding,
    /// Settled while a steer was outstanding; finishes with the last RPC.
    Settled(Box<SettledPrimary>),
}

struct SettledPrimary {
    terminal: PromptTerminal,
    reader: Option<PromptTerminalSender>,
}

enum SteerConfirmation {
    Awaiting {
        authorization: DispatchAuthorization,
        completion: ReservedWorkReply,
    },
    Confirmed,
}

/// A steer outcome to send once the ledger lock is released.
struct SteerSettlement {
    authorization: DispatchAuthorization,
    completion: ReservedWorkReply,
    outcome: SteerOutcome,
}

/// What became of one steer.
enum SteerOutcome {
    Wire(WireOutcome<()>),
    /// Not taken for now; a later one can be.
    WaitsForAnswer,
}

impl SteerSettlement {
    fn send(self) {
        let authorization = self.authorization;
        self.completion
            .send(WorkReply::Dispatch(match self.outcome {
                SteerOutcome::Wire(outcome) => DispatchResult::SteerFinished {
                    authorization,
                    outcome,
                },
                SteerOutcome::WaitsForAnswer => DispatchResult::SteerWaitsForAnswer(authorization),
            }));
    }
}

impl TurnRpcs {
    /// Confirms every steer still awaiting its outcome that was sent after
    /// `after` (every one, for the prompt): an earlier RPC of the turn handed
    /// the turn over while they were outstanding, so the agent took them in.
    fn confirm_awaiting_after(&mut self, after: Option<u64>) -> Vec<SteerSettlement> {
        self.steers
            .range_mut(after.map_or(0, |sequence| sequence + 1)..)
            .map(|(_, steer)| steer)
            .filter_map(
                |steer| match std::mem::replace(steer, SteerConfirmation::Confirmed) {
                    SteerConfirmation::Awaiting {
                        authorization,
                        completion,
                    } => Some(SteerSettlement {
                        authorization,
                        completion,
                        outcome: SteerOutcome::Wire(WireOutcome::Confirmed(())),
                    }),
                    SteerConfirmation::Confirmed => None,
                },
            )
            .collect()
    }
}

/// Settles every steer still awaiting with an unknown outcome.
fn abandon_awaiting(steers: BTreeMap<u64, SteerConfirmation>) -> Vec<SteerSettlement> {
    steers
        .into_values()
        .filter_map(|steer| match steer {
            SteerConfirmation::Awaiting {
                authorization,
                completion,
            } => Some(SteerSettlement {
                authorization,
                completion,
                outcome: SteerOutcome::Wire(WireOutcome::Unknown),
            }),
            SteerConfirmation::Confirmed => None,
        })
        .collect()
}

impl ConcurrentPromptTurns {
    fn turns(&self) -> std::sync::MutexGuard<'_, BTreeMap<TurnKey, TurnRpcs>> {
        self.turns.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The writer is about to send the turn's prompt.
    pub(super) fn primary_sent(&self, key: TurnKey) {
        self.turns().insert(
            key,
            TurnRpcs {
                primary: PrimaryRpc::Outstanding,
                steers: BTreeMap::new(),
                next_sequence: 0,
            },
        );
    }

    /// Admits a steer into the turn when one of its RPCs is still
    /// outstanding; otherwise hands back its authorization and reply, since
    /// the turn has ended on the wire.
    pub(super) fn admit_steer(
        &self,
        key: TurnKey,
        authorization: DispatchAuthorization,
        completion: ReservedWorkReply,
    ) -> Result<SteerTicket, (DispatchAuthorization, ReservedWorkReply)> {
        let mut turns = self.turns();
        let Some(turn) = turns.get_mut(&key).filter(|turn| {
            matches!(turn.primary, PrimaryRpc::Outstanding) || !turn.steers.is_empty()
        }) else {
            return Err((authorization, completion));
        };
        let sequence = turn.next_sequence;
        turn.next_sequence += 1;
        turn.steers.insert(
            sequence,
            SteerConfirmation::Awaiting {
                authorization,
                completion,
            },
        );
        Ok(SteerTicket { key, sequence })
    }

    /// The turn's prompt RPC settled. With no steer outstanding its terminal
    /// is returned to finish the turn now; otherwise it waits for the last
    /// steer, and each awaiting steer is confirmed.
    pub(super) fn primary_settled(
        &self,
        key: TurnKey,
        terminal: PromptTerminal,
        reader: Option<PromptTerminalSender>,
    ) -> Option<(PromptTerminal, Option<PromptTerminalSender>)> {
        let settlements = {
            let mut turns = self.turns();
            match turns.get_mut(&key) {
                Some(turn) if !turn.steers.is_empty() => {
                    let handed_over = terminal
                        .stop_reason()
                        .is_some_and(|stop_reason| stop_reason != StopReason::Cancelled);
                    turn.primary =
                        PrimaryRpc::Settled(Box::new(SettledPrimary { terminal, reader }));
                    if handed_over {
                        turn.confirm_awaiting_after(None)
                    } else {
                        Vec::new()
                    }
                }
                _ => {
                    turns.remove(&key);
                    return Some((terminal, reader));
                }
            }
        };
        settlements.into_iter().for_each(SteerSettlement::send);
        None
    }

    /// The turn's prompt RPC lost its connection: the turn ends unknown and
    /// every awaiting steer with it.
    pub(super) fn primary_lost(&self, key: TurnKey) {
        let removed = self.turns().remove(&key);
        if let Some(turn) = removed {
            abandon_awaiting(turn.steers)
                .into_iter()
                .for_each(SteerSettlement::send);
        }
    }

    /// One steer RPC ended. Settles that steer, confirms any later steer it
    /// handed the turn to, and returns the turn's terminal when this was the
    /// turn's last outstanding RPC after its prompt settled.
    pub(super) fn steer_ended(
        &self,
        ticket: SteerTicket,
        end: SteerRpcEnd,
    ) -> Option<ReleasedTerminal> {
        let (settlements, released) = {
            let mut turns = self.turns();
            let turn = turns.get_mut(&ticket.key)?;
            let mut settlements = Vec::new();
            if let Some(SteerConfirmation::Awaiting {
                authorization,
                completion,
            }) = turn.steers.remove(&ticket.sequence)
            {
                settlements.push(SteerSettlement {
                    authorization,
                    completion,
                    outcome: own_reply_outcome(&end),
                });
            }
            if matches!(end, SteerRpcEnd::ConnectionLost) {
                let removed = turns.remove(&ticket.key);
                let released = removed.and_then(
                    |TurnRpcs {
                         primary, steers, ..
                     }| {
                        settlements.extend(abandon_awaiting(steers));
                        match primary {
                            PrimaryRpc::Settled(settled) => {
                                Some(ReleasedTerminal::ConnectionLost(settled.terminal))
                            }
                            PrimaryRpc::Outstanding => None,
                        }
                    },
                );
                (settlements, released)
            } else if !turn.steers.is_empty() {
                if hands_over(&end) {
                    settlements.extend(turn.confirm_awaiting_after(Some(ticket.sequence)));
                }
                (settlements, None)
            } else if matches!(turn.primary, PrimaryRpc::Settled(_)) {
                let released = turns
                    .remove(&ticket.key)
                    .and_then(|turn| match turn.primary {
                        PrimaryRpc::Settled(settled) => {
                            let SettledPrimary { terminal, reader } = *settled;
                            let terminal = match end {
                                SteerRpcEnd::ConnectionLost => return None,
                                SteerRpcEnd::Replied(Ok(reply)) => {
                                    terminal.with_wire_result(Ok(reply))
                                }
                                // A refused steer took nothing in: the prompt's reply stands.
                                SteerRpcEnd::WaitsForAnswer => terminal,
                                SteerRpcEnd::Replied(Err(error))
                                    if super::owner_output::definite_refusal(&error) =>
                                {
                                    terminal
                                }
                                // The RPC carrying the turn failed: the turn ends with it.
                                SteerRpcEnd::Replied(Err(error)) => {
                                    terminal.with_wire_result(Err(error))
                                }
                            };
                            Some(ReleasedTerminal::Route { terminal, reader })
                        }
                        PrimaryRpc::Outstanding => None,
                    });
                (settlements, released)
            } else {
                (settlements, None)
            }
        };
        settlements.into_iter().for_each(SteerSettlement::send);
        released
    }
}

/// Whether an RPC's end hands the turn over: a reply with an ordinary stop
/// reason, not an error, a lost connection or `cancelled`.
fn hands_over(end: &SteerRpcEnd) -> bool {
    match end {
        SteerRpcEnd::Replied(Ok(reply)) => {
            crate::provider_prompt_result_codec::decode_prompt_result(reply)
                .is_ok_and(|stop_reason| stop_reason != StopReason::Cancelled)
        }
        SteerRpcEnd::Replied(Err(_))
        | SteerRpcEnd::WaitsForAnswer
        | SteerRpcEnd::ConnectionLost => false,
    }
}

/// A steer settled by its own reply: a prompt answered with an ordinary stop
/// reason took the steer in, a definite refusal took nothing, anything else
/// (a cancelled turn, another error, a lost connection) is unknown.
fn own_reply_outcome(end: &SteerRpcEnd) -> SteerOutcome {
    SteerOutcome::Wire(match end {
        SteerRpcEnd::WaitsForAnswer => return SteerOutcome::WaitsForAnswer,
        SteerRpcEnd::Replied(Ok(_)) if hands_over(end) => WireOutcome::Confirmed(()),
        SteerRpcEnd::Replied(Ok(_)) => WireOutcome::Unknown,
        SteerRpcEnd::Replied(Err(error)) if super::owner_output::definite_refusal(error) => {
            WireOutcome::Refused
        }
        SteerRpcEnd::Replied(Err(_)) | SteerRpcEnd::ConnectionLost => WireOutcome::Unknown,
    })
}

#[cfg(test)]
#[path = "concurrent_prompt_turns_test.rs"]
mod tests;
