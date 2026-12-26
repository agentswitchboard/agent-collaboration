//! Thread presence and target-scoped release of admitted ACP bindings.

use collaboration_protocol::SessionId;
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, Weak},
};
use tokio_util::sync::CancellationToken;

type ThreadClaims = HashMap<SessionId, Vec<Weak<CancellationToken>>>;

/// A Host-lifetime view of bindings that still belong to a live backend generation.
#[derive(Clone, Default)]
pub struct CodexSessionPresence {
    loaded: Arc<Mutex<ThreadClaims>>,
    loading: Arc<Mutex<ThreadClaims>>,
    releases: tokio::sync::watch::Sender<()>,
}

impl CodexSessionPresence {
    #[must_use]
    pub fn contains(&self, session_id: &SessionId) -> bool {
        self.loaded
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(session_id)
            .is_some_and(|claims| {
                claims
                    .iter()
                    .filter_map(Weak::upgrade)
                    .any(|retirement| !retirement.is_cancelled())
            })
    }

    /// Retire only this session's bindings. A backend generation can serve
    /// other threads, and a later explicit load must get a fresh claim.
    pub fn release_session(&self, session_id: &SessionId) {
        // A load transfers ownership to a live claim before dropping its
        // loading lease. Retire in that order so there is no gap in coverage.
        for bindings in [&self.loading, &self.loaded] {
            let claims = bindings
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(session_id)
                .unwrap_or_default();
            for claim in claims.into_iter().filter_map(|token| token.upgrade()) {
                claim.cancel();
            }
        }
        self.releases.send_replace(());
    }

    pub(crate) fn releases(&self) -> tokio::sync::watch::Receiver<()> {
        self.releases.subscribe()
    }

    pub(crate) fn claim(
        &self,
        session_id: SessionId,
        retirement: CancellationToken,
    ) -> SessionPresenceLease {
        Self::track(&self.loaded, session_id, retirement)
    }

    pub(crate) fn reserve_load(
        &self,
        session_id: SessionId,
        retirement: CancellationToken,
    ) -> SessionPresenceLease {
        Self::track(&self.loading, session_id, retirement)
    }

    fn track(
        bindings: &Arc<Mutex<ThreadClaims>>,
        session_id: SessionId,
        retirement: CancellationToken,
    ) -> SessionPresenceLease {
        // The allocation identifies this binding's claim independently of the
        // shared lifetime token that fences the whole backend generation.
        let claim = Arc::new(retirement.child_token());
        bindings
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(session_id.clone())
            .or_default()
            .push(Arc::downgrade(&claim));
        SessionPresenceLease {
            state: Arc::downgrade(bindings),
            session_id,
            claim,
        }
    }
}

pub(crate) struct SessionPresenceLease {
    state: Weak<Mutex<ThreadClaims>>,
    session_id: SessionId,
    pub(crate) claim: Arc<CancellationToken>,
}

impl Drop for SessionPresenceLease {
    fn drop(&mut self) {
        let Some(state) = self.state.upgrade() else {
            return;
        };
        let mut state = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let std::collections::hash_map::Entry::Occupied(mut thread) =
            state.entry(self.session_id.clone())
        {
            let own_claim = Arc::downgrade(&self.claim);
            thread.get_mut().retain(|claim| !claim.ptr_eq(&own_claim));
            if thread.get().is_empty() {
                thread.remove();
            }
        }
    }
}

#[cfg(test)]
#[path = "session_presence_test.rs"]
mod tests;
