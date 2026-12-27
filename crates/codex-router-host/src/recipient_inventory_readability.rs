//! Transition-only logging when a recipient session inventory becomes unreadable
//! and when it becomes readable again. Never logs record contents or session ids.

use std::sync::{Mutex, PoisonError};

/// Tracks one inventory's readability across lookups and emits one `warn` line when
/// it becomes unreadable (or changes failure kind) and one `info` line when it
/// becomes readable again.
pub(crate) struct InventoryReadabilityLog {
    program: &'static str,
    unreadable: Mutex<Option<&'static str>>,
}

impl InventoryReadabilityLog {
    pub(crate) const fn new(program: &'static str) -> Self {
        Self {
            program,
            unreadable: Mutex::new(None),
        }
    }

    pub(crate) fn record_readable(&self) {
        let mut state = self
            .unreadable
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(previous_failure) = state.take() {
            tracing::info!(
                program = self.program,
                previous_failure,
                "recipient session inventory is readable again"
            );
        }
    }

    pub(crate) fn record_unreadable(&self, failure: &'static str) {
        let mut state = self
            .unreadable
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *state != Some(failure) {
            *state = Some(failure);
            tracing::warn!(
                program = self.program,
                failure,
                "recipient session inventory could not be read"
            );
        }
    }

    /// Arms a drop guard that records `"no_answer_in_time"` if the lookup future is
    /// dropped before `finish()` is called.
    pub(crate) fn track_pending(&self) -> PendingReadGuard<'_> {
        PendingReadGuard {
            log: self,
            finished: false,
        }
    }
}

/// Records `"no_answer_in_time"` on drop unless `finish()` is called before the read
/// returns, so a lookup cancelled at a caller deadline logs once on failure and once
/// when the inventory answers cleanly again.
pub(crate) struct PendingReadGuard<'a> {
    log: &'a InventoryReadabilityLog,
    finished: bool,
}

impl PendingReadGuard<'_> {
    pub(crate) fn finish(mut self) {
        self.finished = true;
    }
}

impl Drop for PendingReadGuard<'_> {
    fn drop(&mut self) {
        if !self.finished {
            self.log.record_unreadable("no_answer_in_time");
        }
    }
}

#[cfg(test)]
#[path = "recipient_inventory_readability_test.rs"]
mod tests;
