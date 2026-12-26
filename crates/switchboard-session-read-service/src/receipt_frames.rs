//! What a follower is told of a saved event (R71, R75, R80): an item with the request id that
//! placed it; a title change; and a receipt-kind event as its status for a reader who may drive
//! the session, or as a numbered step with no content (no request id, sender or text) for a
//! reader who may only read, so the numbers stay continuous. The raw request never travels.

use switchboard_session_calls::ReadContractVersion;
use switchboard_session_log::{CommandEndOutcome, CommandEvent, SessionLogEventPayload};
use switchboard_session_payloads::{
    CommandReceiptState, CommandReceiptStatus, CommandRefusalCode, SessionEventEncoding,
    SessionEventPayload, SessionEventRecord,
};

/// Whether a follower sees receipts' detail: it may drive the session (D43, R62).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ReceiptDetail {
    Status(ReadContractVersion),
    StepOnly,
}

impl ReceiptDetail {
    pub(crate) fn shows_reasons(self) -> bool {
        matches!(self, Self::Status(ReadContractVersion::V2))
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
                if entry.reason.is_none() {
                    entry.reason = wait.for_entry(&entry.request_id, entry.state == State::Queued);
                }
            }
        }
        cut
    }
}

/// The published record of a saved event, or `None` for the log's own turn and wait events,
/// which advance the position silently.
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
    match payload {
        SessionLogEventPayload::TitleChanged { title } => Some(record(
            request_id,
            SessionEventPayload::TitleChanged {
                title: title.clone(),
            },
        )),
        receipt if receipt.is_receipt() => Some(match detail {
            ReceiptDetail::StepOnly => record("", SessionEventPayload::ReceiptStep),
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
