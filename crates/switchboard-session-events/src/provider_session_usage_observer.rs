//! Tells one observer each usage report a provider session publishes, as the
//! serialized ACP `UsageUpdate` the projection recorded.

use super::{ProviderSessionEventHub, SessionHistory};
use message_board::SessionRef;
use std::sync::Arc;

/// Told each usage report a provider session publishes. Called while the
/// session's history is locked, so it must return without waiting.
pub trait SessionUsageObserver: Send + Sync + 'static {
    fn usage_observed(&self, session: &SessionRef, usage_json: &str);
}

impl ProviderSessionEventHub {
    /// Installs the hub's one usage observer. False when one is installed.
    pub fn install_usage_observer(&self, observer: Arc<dyn SessionUsageObserver>) -> bool {
        self.usage_observer.set(observer).is_ok()
    }

    /// Tells the observer every usage report `session` published since the last time.
    pub(super) fn tell_usage(&self, session: &SessionRef, history: &mut SessionHistory) {
        let reports = history.inventory_metadata.take_usage();
        if let Some(observer) = self.usage_observer.get() {
            for report in &reports {
                observer.usage_observed(session, report);
            }
        }
    }
}

#[cfg(test)]
#[path = "provider_session_usage_observer_test.rs"]
mod tests;
