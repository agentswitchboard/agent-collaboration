//! V30's own reference model of one session, kept apart from the command owner's code: the
//! waiting list in FIFO order with each entry's sender and pause, every request the agent
//! should have been handed in order, and the senders whose drive was withdrawn.

use std::collections::{HashSet, VecDeque};

use workspace_ids::{PersonId, RequestId};

/// One waiting entry as the model expects it.
#[derive(Clone, Debug)]
pub(super) struct ModelEntry {
    pub(super) request: RequestId,
    pub(super) sender: PersonId,
    pub(super) paused: bool,
}

/// What one dispatch should do: the withdrawn entries it holds, in order, and the one it
/// hands to the agent.
#[derive(Debug, Default)]
pub(super) struct Dispatch {
    pub(super) held: Vec<RequestId>,
    pub(super) started: Option<RequestId>,
    /// How many entries could run when it began.
    pub(super) runnable: usize,
}

#[derive(Default)]
pub(super) struct ReferenceModel {
    /// The waiting list, first in first out.
    pub(super) queue: VecDeque<ModelEntry>,
    /// Every request the agent should have been handed, in order.
    pub(super) delivered: Vec<RequestId>,
    /// Requests that waited in the queue and were then handed to the agent.
    pub(super) dispatched_from_queue: HashSet<RequestId>,
    /// Every request a queue step accepted: the targets queue changes pick from.
    pub(super) queued_history: Vec<RequestId>,
    pub(super) revoked_senders: HashSet<PersonId>,
    /// Requests of a revoked sender not handed to the agent before the revocation.
    pub(super) never_deliverable: HashSet<RequestId>,
}

impl ReferenceModel {
    /// R66: a queued prompt starts at once only on an idle session with nothing waiting.
    pub(super) fn idle_now(&self, running: bool) -> bool {
        !running && self.queue.is_empty()
    }

    pub(super) fn any_paused(&self) -> bool {
        self.queue.iter().any(|entry| entry.paused)
    }

    pub(super) fn waits(&self, request: &RequestId) -> bool {
        self.queue.iter().any(|entry| entry.request == *request)
    }

    pub(super) fn remove(&mut self, request: &RequestId) {
        self.queue.retain(|entry| entry.request != *request);
    }

    /// D37: every entry pauses.
    pub(super) fn pause_all(&mut self) {
        for entry in &mut self.queue {
            entry.paused = true;
        }
    }

    pub(super) fn resume_all(&mut self) {
        for entry in &mut self.queue {
            entry.paused = false;
        }
    }

    pub(super) fn release(&mut self, request: &RequestId) {
        for entry in &mut self.queue {
            if entry.request == *request {
                entry.paused = false;
            }
        }
    }

    /// R66, R70: on an idle session the first entry that is not paused (or the named one)
    /// runs; one whose sender lost drive pauses the queue.
    pub(super) fn dispatch(&mut self, named: Option<&RequestId>) -> Dispatch {
        let mut dispatch = Dispatch {
            runnable: self.queue.iter().filter(|entry| !entry.paused).count(),
            ..Dispatch::default()
        };
        {
            let Some(index) = self.queue.iter().position(|entry| {
                !entry.paused && named.is_none_or(|named| entry.request == *named)
            }) else {
                return dispatch;
            };
            let entry = self.queue.get(index).expect("entry at its index");
            if self.revoked_senders.contains(&entry.sender) {
                dispatch.held.push(entry.request.clone());
                self.pause_all();
                return dispatch;
            }
            let entry = self.queue.remove(index).expect("entry at its index");
            self.delivered.push(entry.request.clone());
            self.dispatched_from_queue.insert(entry.request.clone());
            dispatch.started = Some(entry.request);
            dispatch
        }
    }

    pub(super) fn revoke(&mut self, sender: &PersonId) {
        self.revoked_senders.insert(sender.clone());
        self.never_deliverable.extend(
            self.queue
                .iter()
                .filter(|entry| entry.sender == *sender)
                .map(|entry| entry.request.clone()),
        );
    }

    /// A queue change's target: one of the queued requests, most recent first.
    pub(super) fn pick_target(&self, pick: u8) -> Option<RequestId> {
        let len = self.queued_history.len();
        self.queued_history
            .iter()
            .rev()
            .nth(usize::from(pick) % len.max(1))
            .cloned()
    }
}
