//! The waiting list as the receipt events make it (R66, R72, R80): one pure fold, used to
//! rebuild the list from the log alone and to check the current index.

use std::collections::BTreeMap;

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
    pub prompt: AdmittedPrompt,
    /// The sender's admitted authority, for the check at effect (R70).
    pub authority: QueuedAuthority,
    pub queued_event_number: u64,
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
                WaitingEntryChange::Released => {
                    if let Some(entry) = self.by_request.get_mut(target_request_id.as_str()) {
                        entry.state = WaitingState::Queued;
                        entry.version = entry.version.saturating_add(1);
                    }
                }
            },
            CommandEvent::QueuePaused { .. } => {
                self.move_all(WaitingState::Queued, WaitingState::Paused)
            }
            CommandEvent::QueueResumed => self.move_all(WaitingState::Paused, WaitingState::Queued),
            CommandEvent::Placed { .. }
            | CommandEvent::SeenAtAgent
            | CommandEvent::Ended { .. }
            | CommandEvent::Retired { .. } => {
                self.claimed.remove(request_id);
            }
            CommandEvent::Received { .. } => {}
        }
    }

    fn move_all(&mut self, from: WaitingState, to: WaitingState) {
        for entry in self.by_request.values_mut() {
            if entry.state == from {
                entry.state = to;
                entry.version = entry.version.saturating_add(1);
            }
        }
    }

    /// The waiting entries, first in first out.
    #[must_use]
    pub fn entries(&self) -> Vec<WaitingEntry> {
        let mut entries: Vec<WaitingEntry> = self.by_request.values().cloned().collect();
        entries.sort_by_key(|entry| entry.order);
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
