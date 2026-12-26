//! The waiting list as the receipt events make it (R66, R72, R80): one pure fold, used to
//! rebuild the list from the log alone and to check the current index.

use std::collections::BTreeMap;

use switchboard_session_payloads::{WaitingReason, WaitingReasonKind};
use workspace_ids::RequestId;

use crate::command_events::{
    AdmittedPrompt, CommandEndOutcome, CommandEvent, QueuedAuthority, ReceiptAction,
    WaitingEntryChange, WaitingState,
};

/// A20 bounds both queue admission and the list kept by a page pin.
pub const MAX_WAITING_ENTRIES: usize = 32;

/// One prompt waiting to run.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WaitingEntry {
    pub request_id: RequestId,
    pub order: u32,
    /// From 1; every change to the entry bumps it (R67).
    pub version: u32,
    pub state: WaitingState,
    pub hold_reason: Option<WaitingReason>,
    pub prompt: AdmittedPrompt,
    /// The sender's admitted authority, for the check at effect (R70).
    pub authority: QueuedAuthority,
    pub queued_event_number: u64,
}

impl WaitingEntry {
    #[must_use]
    pub fn cannot_be_sent(&self) -> bool {
        self.hold_reason
            .is_some_and(|reason| reason.kind() == WaitingReasonKind::CannotBeSent)
    }
}

/// The waiting list of one session, in FIFO order.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct WaitingList {
    by_request: BTreeMap<String, WaitingEntry>,
    claimed: BTreeMap<String, WaitingEntry>,
}

impl WaitingList {
    /// Applies one saved event of the session's log; any event that is not a command's
    /// receipt leaves the list as it is.
    pub fn apply(&mut self, request_id: &str, event_number: u64, event: &CommandEvent) {
        match event {
            CommandEvent::Queued {
                receipt,
                queue_order,
                state,
                waiting_reason,
                authority,
            } => {
                let (ReceiptAction::Prompt { prompt }, Ok(parsed)) =
                    (&receipt.action, request_id.parse::<RequestId>())
                else {
                    return;
                };
                self.by_request.insert(
                    request_id.to_owned(),
                    WaitingEntry {
                        request_id: parsed,
                        order: *queue_order,
                        version: 1,
                        state: *state,
                        hold_reason: *waiting_reason,
                        prompt: prompt.clone(),
                        authority: authority.clone(),
                        queued_event_number: event_number,
                    },
                );
            }
            CommandEvent::Claimed { .. } => {
                if let Some(entry) = self.by_request.remove(request_id) {
                    self.claimed.insert(request_id.to_owned(), entry);
                }
            }
            CommandEvent::HandedBack { entry_version, .. } => {
                if let Some(mut entry) = self.claimed.remove(request_id) {
                    entry.version = *entry_version;
                    entry.state = WaitingState::Queued;
                    entry.hold_reason = None;
                    self.by_request.insert(request_id.to_owned(), entry);
                }
            }
            CommandEvent::Refused { .. }
            | CommandEvent::Ended {
                outcome: CommandEndOutcome::FailedBeforeEffect { .. },
            } => {
                self.claimed.remove(request_id);
                self.by_request.remove(request_id);
            }
            CommandEvent::EntryChanged {
                target_request_id,
                change,
            } => match change {
                WaitingEntryChange::Cancelled
                | WaitingEntryChange::PulledBack
                | WaitingEntryChange::Expired => {
                    self.by_request.remove(target_request_id.as_str());
                }
                WaitingEntryChange::Held {
                    reason: WaitingReason::MayHaveBeenSent,
                } => {
                    let target = target_request_id.as_str();
                    if let Some(mut entry) = self.claimed.remove(target) {
                        entry.state = WaitingState::Paused;
                        entry.hold_reason = Some(WaitingReason::MayHaveBeenSent);
                        entry.version = u32::try_from(event_number).unwrap_or(u32::MAX);
                        self.by_request.insert(target.to_owned(), entry);
                    }
                }
                WaitingEntryChange::Held { reason } => {
                    if let Some(entry) = self.by_request.get_mut(target_request_id.as_str()) {
                        entry.state = WaitingState::Paused;
                        entry.hold_reason = Some(*reason);
                        entry.version = entry.version.saturating_add(1);
                    }
                }
                WaitingEntryChange::Released => {
                    if let Some(entry) = self.by_request.get_mut(target_request_id.as_str()) {
                        entry.state = WaitingState::Queued;
                        entry.hold_reason = None;
                        entry.version = entry.version.saturating_add(1);
                    }
                }
            },
            CommandEvent::QueuePaused { waiting_reason, .. } => {
                self.move_all(WaitingState::Queued, WaitingState::Paused, *waiting_reason)
            }
            CommandEvent::QueueResumed => {
                self.move_all(WaitingState::Paused, WaitingState::Queued, None)
            }
            CommandEvent::Placed { .. }
            | CommandEvent::SeenAtAgent
            | CommandEvent::Ended { .. }
            | CommandEvent::Retired { .. } => {
                self.claimed.remove(request_id);
                self.by_request.remove(request_id);
            }
            CommandEvent::Received { .. } => {}
        }
    }

    fn move_all(&mut self, from: WaitingState, to: WaitingState, reason: Option<WaitingReason>) {
        for entry in self.by_request.values_mut() {
            if entry.state == from
                && !entry
                    .hold_reason
                    .is_some_and(|r| r.kind() == WaitingReasonKind::CannotBeSent)
            {
                entry.hold_reason = reason;
                entry.state = to;
                entry.version = entry.version.saturating_add(1);
            }
        }
    }

    /// The waiting entries, first in first out.
    #[must_use]
    pub fn entries(&self) -> Vec<WaitingEntry> {
        let mut entries: Vec<WaitingEntry> = self.by_request.values().cloned().collect();
        entries.sort_by_key(|entry| (entry.order, entry.queued_event_number));
        entries
    }

    #[must_use]
    pub fn get(&self, request_id: &str) -> Option<&WaitingEntry> {
        self.by_request.get(request_id)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.by_request.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.by_request.is_empty()
    }
}

#[cfg(test)]
#[path = "waiting_list_test.rs"]
mod tests;
