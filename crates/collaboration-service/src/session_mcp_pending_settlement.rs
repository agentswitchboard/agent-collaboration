//! How a request presenting a pending Hop 1 token waits for that token's creation to settle.
//!
//! A pending token's entry holds the sending half; [`bind_wait`] is built from a receiver
//! taken under the registry lock, so a bind or revoke racing the check is never missed. There
//! is no timer: creation always binds or revokes its token, and a request that goes away drops
//! its wait.

use collaboration_contracts::BindWait;
use collaboration_protocol::SessionRef;
use tokio::sync::watch;

/// How a pending token's creation settled, as seen by requests waiting on it.
pub(super) enum PendingSettlement {
    Waiting,
    Bound(SessionRef),
    Revoked,
}

/// Waits on `settlement` for the first value other than `Waiting`. A channel closed before
/// that reads as revoked.
pub(super) fn bind_wait(mut settlement: watch::Receiver<PendingSettlement>) -> BindWait {
    BindWait::new(async move {
        let settled = settlement
            .wait_for(|value| !matches!(value, PendingSettlement::Waiting))
            .await
            .ok()?;
        match &*settled {
            PendingSettlement::Bound(session) => Some(session.clone()),
            PendingSettlement::Waiting | PendingSettlement::Revoked => None,
        }
    })
}

#[cfg(any(test, feature = "test-support"))]
impl super::SessionMcpTokenRegistry {
    /// How many requests are waiting on the pending token `handle` names to settle; zero once
    /// it is bound or revoked.
    #[must_use]
    pub fn pending_bind_waiters(&self, handle: &super::PendingMcpTokenHandle) -> usize {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state
            .pending_by_handle
            .get(handle)
            .and_then(|digest| state.by_digest.get(digest))
            .map_or(0, |entry| match entry {
                super::TokenEntry::PendingBind { settlement, .. } => settlement.receiver_count(),
                super::TokenEntry::Bound { .. } => 0,
            })
    }
}

#[cfg(test)]
#[path = "session_mcp_pending_settlement_test.rs"]
mod tests;
