//! Only committed changes leave Central. Each due batch has its own flush,
//! independent of socket handlers that may finish between two due rows.
use central_link_protocol::{LiveTopic, LiveTopicSet};
use std::sync::{Arc, Mutex, PoisonError};

pub trait LiveChangeNoticeSink: Send + Sync {
    fn send(&self, topics: LiveTopicSet);
}

impl<F: Fn(LiveTopicSet) + Send + Sync> LiveChangeNoticeSink for F {
    fn send(&self, topics: LiveTopicSet) {
        self(topics);
    }
}

#[derive(Default)]
struct PendingChanges {
    topics: LiveTopicSet,
    scopes: usize,
}

pub struct LiveChanges {
    events: Mutex<PendingChanges>,
    due: Mutex<PendingChanges>,
    sender: Arc<dyn LiveChangeNoticeSink>,
}

impl Default for LiveChanges {
    fn default() -> Self {
        Self::new(Arc::new(|_| {}))
    }
}

impl LiveChanges {
    pub fn new(sender: Arc<dyn LiveChangeNoticeSink>) -> Self {
        Self {
            events: Mutex::default(),
            due: Mutex::default(),
            sender,
        }
    }

    /// Called after a mutating transaction releases its committed effects.
    pub fn mark_committed(&self, topic: LiveTopic) {
        self.mark(&self.events, topic);
    }

    pub fn mark_due_approval_committed(&self) {
        self.mark(&self.due, LiveTopic::Approvals);
    }

    fn mark(&self, pending: &Mutex<PendingChanges>, topic: LiveTopic) {
        let mut state = pending.lock().unwrap_or_else(PoisonError::into_inner);
        state.topics.insert(topic);
        // Background recovery can commit after the initiating socket handler has left.
        if state.scopes == 0 {
            let topics = std::mem::take(&mut state.topics);
            drop(state);
            self.sender.send(topics);
        }
    }

    pub(crate) fn event(&self) -> EventScope<'_> {
        self.scope(&self.events)
    }
    pub(crate) fn due_batch(&self) -> EventScope<'_> {
        self.scope(&self.due)
    }

    fn scope<'a>(&'a self, pending: &'a Mutex<PendingChanges>) -> EventScope<'a> {
        pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .scopes += 1;
        EventScope {
            pending,
            sender: self.sender.as_ref(),
        }
    }
}

#[must_use]
pub struct EventScope<'a> {
    pending: &'a Mutex<PendingChanges>,
    sender: &'a dyn LiveChangeNoticeSink,
}

impl Drop for EventScope<'_> {
    fn drop(&mut self) {
        let topics = {
            let mut state = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
            state.scopes -= 1;
            std::mem::take(&mut state.topics)
        };
        if !topics.is_empty() {
            self.sender.send(topics);
        }
    }
}

#[cfg(test)]
#[path = "live_changes_test.rs"]
mod tests;
