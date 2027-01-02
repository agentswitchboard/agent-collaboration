//! What a follower is told of a saved event (R71, R75, R80): an item with the request id that
//! placed it; a title change; and a receipt-kind event as its status for a reader who may drive
//! the session, or as a numbered step with no content (no request id, sender or text) for a
//! reader who may only read, so the numbers stay continuous. The raw request never travels.

use switchboard_session_calls::ReadContractVersion;
use switchboard_session_log::{
    CommandEndOutcome, CommandEvent, SessionLogEventPayload, TurnEndOutcome,
};
use switchboard_session_payloads::{
    CommandReceiptState, CommandReceiptStatus, CommandRefusalCode, SessionEventEncoding,
    SessionEventPayload, SessionEventRecord, TurnOutcome, TurnState,
};

/// Whether a follower sees receipts' detail: it may drive the session (D43, R62).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReceiptDetail {
    Status(ReadContractVersion),
    StepOnly(ReadContractVersion),
}

impl ReceiptDetail {
    pub(crate) fn shows_turns(self) -> bool {
        match self {
            Self::StepOnly(version) | Self::Status(version) => version.supports_v2(),
        }
    }

    pub(crate) fn shows_reasons(self) -> bool {
        matches!(self, Self::Status(version) if version.supports_v2())
    }

    /// The pin keeps the original cut. Its continuation can have less authority.
    pub(crate) fn project(
        self,
        mut cut: crate::captured_position::CapturedPosition,
        wait: Option<&crate::PassingWait>,
    ) -> crate::captured_position::CapturedPosition {
        use switchboard_session_calls::WaitingPromptState as State;
        if !self.shows_reasons() {
            cut.unreadable_waiting = None;
            cut.waiting = cut
                .waiting
                .iter()
                .filter_map(|entry| {
                    let mut visible = entry.clone();
                    visible.reason = None;
                    visible.state = match entry.state {
                        State::Queued => State::Queued,
                        State::Paused | State::CannotBeSent => State::Paused,
                        State::MayHaveBeenSent => return None,
                    };
                    Some(visible)
                })
                .collect();
        } else if let Some(wait) = wait {
            for entry in std::sync::Arc::make_mut(&mut cut.waiting) {
                if entry.reason.is_none() && entry.state == State::Queued {
                    entry.reason = Some(match (self, wait.reason) {
                        (
                            Self::Status(ReadContractVersion::V2),
                            switchboard_session_payloads::WaitingReason::AccountSwitching,
                        ) => switchboard_session_payloads::WaitingReason::StopSettling,
                        (_, reason) => reason,
                    });
                }
            }
        }
        cut
    }
}

/// Project a saved event for this reader. Version one skips turn and wait records.
pub(crate) fn published_record(
    request_id: &str,
    payload: &SessionLogEventPayload,
    detail: ReceiptDetail,
) -> Option<SessionEventRecord> {
    let record = |request_id: &str, payload| SessionEventRecord {
        format_version: switchboard_session_log::SESSION_LOG_FORMAT_VERSION,
        encoding: SessionEventEncoding::PlainJson,
        request_id: request_id.to_owned(),
        payload,
    };
    if let Some(item) = payload.item() {
        return Some(record(
            request_id,
            SessionEventPayload::Item {
                item: Box::new(item.clone()),
            },
        ));
    }
    let turn = |turn_id, state, outcome| {
        record(
            "",
            SessionEventPayload::TurnChanged {
                turn_id,
                state,
                outcome,
            },
        )
    };
    match payload {
        SessionLogEventPayload::TurnStarted { turn_id } if detail.shows_turns() => {
            Some(turn(turn_id.clone(), TurnState::Running, None))
        }
        SessionLogEventPayload::TurnEnded { turn_id, outcome } if detail.shows_turns() => {
            Some(turn(
                turn_id.clone(),
                TurnState::Ended,
                match outcome {
                    TurnEndOutcome::Ended => None,
                    TurnEndOutcome::Lost => Some(TurnOutcome::Lost),
                },
            ))
        }
        SessionLogEventPayload::TurnInterrupted { turn_id } if detail.shows_turns() => {
            Some(turn(turn_id.clone(), TurnState::Interrupted, None))
        }
        SessionLogEventPayload::ApprovalWaitOpened { turn_id, .. }
        | SessionLogEventPayload::ApprovalWaitClosed { turn_id, .. }
            if detail.shows_turns() =>
        {
            Some(record(
                "",
                SessionEventPayload::ApprovalsChanged {
                    turn_id: turn_id.clone(),
                },
            ))
        }
        SessionLogEventPayload::AccountStateChanged { payload } => {
            let (ReceiptDetail::StepOnly(version) | ReceiptDetail::Status(version)) = detail;
            version.supports_v3().then(|| {
                record(
                    request_id,
                    SessionEventPayload::AccountStateChanged {
                        payload: payload.clone(),
                    },
                )
            })
        }
        SessionLogEventPayload::TitleChanged { title } => Some(record(
            request_id,
            SessionEventPayload::TitleChanged {
                title: title.clone(),
            },
        )),
        receipt if receipt.is_receipt() => Some(match detail {
            ReceiptDetail::StepOnly(_) => record("", SessionEventPayload::ReceiptStep),
            ReceiptDetail::Status(version) => record(
                request_id,
                SessionEventPayload::ReceiptStatus {
                    status: receipt_status(receipt, version),
                },
            ),
        }),
        _ => None,
    }
}

fn receipt_status(
    payload: &SessionLogEventPayload,
    version: ReadContractVersion,
) -> CommandReceiptStatus {
    let status = |state, turn_id, refusal: Option<CommandRefusalCode>| CommandReceiptStatus {
        waiting_reason: match payload {
            SessionLogEventPayload::Command { command }
                if ReceiptDetail::Status(version).shows_reasons() =>
            {
                match command {
                    CommandEvent::QueuePaused { waiting_reason, .. }
                    | CommandEvent::Queued { waiting_reason, .. } => *waiting_reason,
                    CommandEvent::EntryChanged {
                        change: switchboard_session_log::WaitingEntryChange::Held { reason },
                        ..
                    } => Some(*reason),
                    _ => None,
                }
            }
            _ => None,
        },
        state,
        turn_id,
        refusal: refusal
            .filter(|reason| version != ReadContractVersion::V1 || reason.known_to_v1()),
    };
    let SessionLogEventPayload::Command { command } = payload else {
        // A fork's record: the fork command did what it asked.
        return status(CommandReceiptState::Ended, None, None);
    };
    match command {
        CommandEvent::Claimed { turn_id, .. } => {
            status(CommandReceiptState::Claimed, turn_id.clone(), None)
        }
        CommandEvent::Placed { turn_id, .. } => {
            status(CommandReceiptState::Placed, Some(turn_id.clone()), None)
        }
        CommandEvent::Refused { reason, .. } => {
            status(CommandReceiptState::Refused, None, Some(*reason))
        }
        CommandEvent::Ended {
            outcome: CommandEndOutcome::FailedBeforeEffect { reason },
        } => status(CommandReceiptState::FailedBeforeEffect, None, Some(*reason)),
        CommandEvent::EntryChanged { change, .. } => {
            status(CommandEvent::entry_state(*change), None, None)
        }
        CommandEvent::QueuePaused { .. } => status(CommandReceiptState::Paused, None, None),
        CommandEvent::QueueResumed => status(CommandReceiptState::Resumed, None, None),
        other => status(
            other.own_state().unwrap_or(CommandReceiptState::Received),
            None,
            None,
        ),
    }
}

#[cfg(test)]
#[path = "receipt_frames_test.rs"]
mod tests;
