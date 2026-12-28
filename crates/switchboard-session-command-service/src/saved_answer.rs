//! The saved answer to a request on record (R60), read back from its own events in the log, so
//! a repeat after a dropped link or a restart gets the first answer and nothing acts again.

use std::num::NonZeroU32;

use switchboard_session_calls::{CommandEnding, ForkedSession, PulledBackPart, QueueChange};
use switchboard_session_log::{
    AdmittedPart, CommandEndOutcome, CommandEvent, PromptVerb, QueueChangeKind, ReceiptAction,
    SessionLogEventPayload, StoredSessionLogEvent, WaitingEntry,
};
use switchboard_session_payloads::CommandRefusalCode;

use crate::command_values::next_move;

/// The answer the first decision of a request gave, from its events and the waiting list.
/// `None` when the events hold no receipt (a retirement is answered by the status question).
pub(crate) fn saved_answer(
    events: &[StoredSessionLogEvent],
    waiting: &[WaitingEntry],
    pulled_back_parts: Option<Vec<PulledBackPart>>,
) -> Option<CommandEnding> {
    let mut action: Option<&ReceiptAction> = None;
    let mut answer: Option<CommandEnding> = None;
    let mut claimed_turn = None;
    let mut forked: Option<ForkedSession> = None;
    for event in events {
        let number = event.event_number;
        match &event.record.payload {
            SessionLogEventPayload::Command { command } => match command {
                CommandEvent::Received { receipt } => {
                    action = Some(&receipt.action);
                    answer = Some(CommandEnding::Received {
                        event_number: number,
                    });
                }
                CommandEvent::Queued { .. } | CommandEvent::HandedBack { .. } => {
                    if let CommandEvent::Queued { receipt, .. } = command {
                        action = Some(&receipt.action);
                    }
                    let entry = waiting
                        .iter()
                        .find(|entry| entry.request_id.as_str() == event.record.request_id);
                    answer = entry.and_then(|entry| {
                        Some(CommandEnding::Queued {
                            event_number: number,
                            order: NonZeroU32::new(entry.order)?,
                            version: NonZeroU32::new(entry.version)?,
                        })
                    });
                }
                CommandEvent::Claimed { turn_id, .. } => {
                    claimed_turn = turn_id.clone();
                    answer = Some(CommandEnding::MayHaveHappened {
                        event_number: number,
                    });
                }
                CommandEvent::Placed { turn_id, item_id } => {
                    let steered = matches!(
                        action,
                        Some(ReceiptAction::Prompt { prompt }) if matches!(prompt.verb, PromptVerb::Steer { turn_id: ref named, .. } if named == turn_id)
                    );
                    answer = Some(if steered {
                        CommandEnding::Steered {
                            event_number: number,
                            turn_id: turn_id.clone(),
                            item_id: item_id.clone(),
                        }
                    } else {
                        CommandEnding::Started {
                            event_number: number,
                            turn_id: turn_id.clone(),
                            item_id: item_id.clone(),
                        }
                    });
                }
                CommandEvent::Refused { reason, .. } => answer = Some(refused(*reason, number)),
                CommandEvent::Ended {
                    outcome: CommandEndOutcome::FailedBeforeEffect { reason },
                } => answer = Some(refused(*reason, number)),
                CommandEvent::Ended {
                    outcome: CommandEndOutcome::Done,
                } => {
                    answer = match action {
                        Some(ReceiptAction::Compact) => Some(CommandEnding::CompactionStarted {
                            event_number: number,
                            turn_id: claimed_turn.clone()?,
                        }),
                        _ => ended(action, number, forked.take(), pulled_back_parts.clone())
                            .or(answer),
                    };
                }
                CommandEvent::SeenAtAgent
                | CommandEvent::EntryChanged { .. }
                | CommandEvent::QueuePaused { .. }
                | CommandEvent::QueueResumed
                | CommandEvent::Retired { .. } => {}
            },
            SessionLogEventPayload::Forked {
                child_history_id,
                child_session_id,
                central_session_id,
                ..
            } => {
                forked = Some(ForkedSession {
                    session_id: child_session_id.parse().ok()?,
                    central_session_id: central_session_id.parse().ok()?,
                    history_id: child_history_id.parse().ok()?,
                });
            }
            _ => {}
        }
    }
    answer
}

fn refused(reason: CommandRefusalCode, event_number: u64) -> CommandEnding {
    CommandEnding::Refused {
        reason,
        next: next_move(reason),
        event_number: Some(event_number),
        expected_sequence: None,
    }
}

fn ended(
    action: Option<&ReceiptAction>,
    number: u64,
    forked: Option<ForkedSession>,
    pulled_back_parts: Option<Vec<PulledBackPart>>,
) -> Option<CommandEnding> {
    Some(match action? {
        ReceiptAction::QueueChange { change, .. } => CommandEnding::QueueChanged {
            event_number: number,
            change: match change {
                QueueChangeKind::Delete => QueueChange::Deleted,
                QueueChangeKind::PullBack => QueueChange::PulledBack {
                    parts: pulled_back_parts.unwrap_or_default(),
                },
                QueueChangeKind::SendNow => QueueChange::Released,
            },
        },
        ReceiptAction::ResumeQueue => CommandEnding::QueueChanged {
            event_number: number,
            change: QueueChange::Resumed,
        },
        ReceiptAction::Interrupt { turn_id } => CommandEnding::StopRequested {
            event_number: number,
            turn_id: turn_id.clone(),
        },
        ReceiptAction::Rename { title } => CommandEnding::Renamed {
            event_number: number,
            title: title.clone(),
        },
        ReceiptAction::Fork { .. } => CommandEnding::Forked {
            event_number: number,
            child: forked?,
        },
        ReceiptAction::Close => CommandEnding::Closed {
            event_number: number,
        },
        ReceiptAction::Reopen => CommandEnding::Reopened {
            event_number: number,
        },
        ReceiptAction::Archive => CommandEnding::Archived {
            event_number: number,
        },
        ReceiptAction::Compact | ReceiptAction::Prompt { .. } => {
            return None;
        }
    })
}

/// The waiting entry a pull-back named, when `events` are a pull-back's own events.
pub(crate) fn pulled_back_target(events: &[StoredSessionLogEvent]) -> Option<String> {
    events.iter().find_map(|event| match &event.record.payload {
        SessionLogEventPayload::Command {
            command: CommandEvent::Received { receipt },
        } => match &receipt.action {
            ReceiptAction::QueueChange {
                target_request_id,
                change: QueueChangeKind::PullBack,
                ..
            } => Some(target_request_id.to_string()),
            _ => None,
        },
        _ => None,
    })
}

/// The parts a queued prompt was admitted with, from its own queued receipt: the parts a
/// repeat of the pull-back that took it gets back (R60, R67), after the entry left the list.
pub(crate) fn queued_parts(target_events: &[StoredSessionLogEvent]) -> Option<Vec<PulledBackPart>> {
    target_events
        .iter()
        .find_map(|event| match &event.record.payload {
            SessionLogEventPayload::Command {
                command: CommandEvent::Queued { receipt, .. },
            } => match &receipt.action {
                ReceiptAction::Prompt { prompt } => Some(composer_parts(&prompt.parts)),
                _ => None,
            },
            _ => None,
        })
}

/// A waiting prompt's parts as the composer gets them back (R67): whole, so a body kept by
/// reference returns as its reference, never cut to its preview (R78).
pub(crate) fn composer_parts(parts: &[AdmittedPart]) -> Vec<PulledBackPart> {
    parts
        .iter()
        .map(|part| match part {
            AdmittedPart::Attachment {
                attachment_id,
                media_type,
                name,
                bytes,
            } => PulledBackPart::Attachment {
                attachment_id: attachment_id.clone(),
                media_type: media_type.clone(),
                name: name.clone(),
                bytes: *bytes,
            },
            AdmittedPart::Text { text } => PulledBackPart::Text { text: text.clone() },
            AdmittedPart::ByReference { preview, body_ref } => PulledBackPart::ByReference {
                preview: preview.clone(),
                body_ref: body_ref.clone(),
            },
        })
        .collect()
}
