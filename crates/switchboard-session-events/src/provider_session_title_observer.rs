//! Tells one observer each committed change of a provider session's title,
//! read from the same `SessionInfo` metadata the session inventory shows.

use super::{ProviderSessionEventHub, SessionHistory};
use message_board::SessionRef;
use std::sync::Arc;

/// Told each committed change of a provider session's title. Called while
/// the session's history is locked, so it must return without waiting.
pub trait SessionTitleObserver: Send + Sync + 'static {
    /// `title` is `None` when the provider cleared it.
    fn title_changed(&self, session: &SessionRef, title: Option<&str>);
}

impl ProviderSessionEventHub {
    /// Installs the hub's one title observer. False when one is installed.
    pub fn install_title_observer(&self, observer: Arc<dyn SessionTitleObserver>) -> bool {
        self.title_observer.set(observer).is_ok()
    }

    /// Tells the observer of `session`'s title, when it changed since the
    /// last time.
    pub(super) fn tell_title_change(&self, session: &SessionRef, history: &mut SessionHistory) {
        if let Some(title) = history.inventory_metadata.take_name_change()
            && let Some(observer) = self.title_observer.get()
        {
            observer.title_changed(session, title);
        }
    }
}

#[cfg(test)]
#[path = "provider_session_title_observer_test.rs"]
mod tests;
