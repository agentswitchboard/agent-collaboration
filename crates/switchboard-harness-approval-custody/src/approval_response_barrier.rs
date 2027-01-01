//! Admission, reply commitment and drainage for one provider approval scope.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, MutexGuard, PoisonError, atomic::AtomicBool},
};
use switchboard_harness_contracts::PendingTurnResponse;
use tokio_util::sync::CancellationToken;

#[derive(Default)]
pub(crate) struct PolicyStop {
    pub(crate) started: AtomicBool,
    pub(crate) finished: CancellationToken,
}

#[derive(Default)]
pub struct PermissionResponseBarrier {
    scope: Mutex<ResponseScope>,
    ended: CancellationToken,
    drained: tokio::sync::Notify,
}

#[derive(Default)]
struct ResponseScope {
    pending: BTreeMap<PendingTurnResponse, usize>,
    closed: bool,
}

impl PermissionResponseBarrier {
    fn scope(&self) -> MutexGuard<'_, ResponseScope> {
        self.scope.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn track(
        self: &Arc<Self>,
        method: &'static str,
        id: String,
        peer: Arc<dyn switchboard_harness_contracts::RequestCancellationSignal>,
        cancelling: CancellationToken,
    ) -> Option<PermissionResponseGuard> {
        let key = PendingTurnResponse {
            method,
            request_id: id,
        };
        let mut scope = self.scope();
        if scope.closed {
            return None;
        }
        *scope.pending.entry(key.clone()).or_default() += 1;
        Some(PermissionResponseGuard {
            barrier: Arc::clone(self),
            key,
            peer,
            cancelling,
        })
    }

    /// Close admission and answer commitment before signaling pending requests.
    pub(crate) fn close(&self) -> bool {
        let mut scope = self.scope();
        scope.closed = true;
        !scope.pending.is_empty()
    }

    pub(crate) fn signal_end(&self) {
        self.ended.cancel();
    }

    pub(crate) async fn ended(&self) {
        self.ended.cancelled().await;
    }

    pub fn is_open(&self) -> bool {
        !self.scope().closed
    }

    pub(crate) fn reserve_stop<T>(
        &self,
        had_pending_at_close: bool,
        reserve: impl FnOnce() -> T,
    ) -> Option<T> {
        let scope = self.scope();
        (had_pending_at_close || !scope.closed).then(reserve)
    }

    #[cfg(feature = "test-observation")]
    pub(crate) fn lock_available_for_test(&self) -> bool {
        self.scope.try_lock().is_ok()
    }

    pub(crate) fn pending_responses(&self) -> Vec<PendingTurnResponse> {
        self.scope().pending.keys().cloned().collect()
    }

    pub async fn wait_drained(&self) {
        loop {
            let notified = self.drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.scope().pending.is_empty() {
                return;
            }
            notified.await;
        }
    }
}

pub struct PermissionResponseGuard {
    barrier: Arc<PermissionResponseBarrier>,
    key: PendingTurnResponse,
    peer: Arc<dyn switchboard_harness_contracts::RequestCancellationSignal>,
    cancelling: CancellationToken,
}

/// Result of checking peer withdrawal and owner-scope closure under the response barrier lock.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResponseCommitDisposition {
    /// Owner scope is open and the peer has not withdrawn the request.
    Open,
    /// Owner scope closed while the request was still unwithdrawn; emit cancellation reply.
    ScopeClosed,
    /// Peer already withdrew the request via `$/cancel_request`; retire/suppress with zero reply.
    PeerWithdrawn,
}

impl PermissionResponseGuard {
    /// Returns whether this request's exact owner scope is still open and not cancelling.
    /// Checked inside `admission_order` so turn cancel, generation retirement, session close,
    /// and connection loss fence late admissions without retaining per-turn tombstones.
    pub fn scope_is_active(&self) -> bool {
        !self.cancelling.is_cancelled() && self.barrier.is_open()
    }

    /// The response enqueue and scope closure are serialized for this request.
    pub fn commit<T>(&self, reply: impl FnOnce(ResponseCommitDisposition) -> T) -> T {
        let scope = self.barrier.scope();
        // Keep the SDK's non-blocking enqueue under this lock so scope closure
        // cannot interleave. Peer withdrawal ALWAYS wins over scope closure so
        // an already-withdrawn callback is retired/suppressed without replying.
        let disposition = if self.peer.is_cancelled() {
            ResponseCommitDisposition::PeerWithdrawn
        } else if scope.closed {
            ResponseCommitDisposition::ScopeClosed
        } else {
            ResponseCommitDisposition::Open
        };
        reply(disposition)
    }
}

impl Drop for PermissionResponseGuard {
    fn drop(&mut self) {
        let drained = {
            let mut scope = self.barrier.scope();
            if let Some(count) = scope.pending.get_mut(&self.key) {
                *count -= 1;
                if *count == 0 {
                    scope.pending.remove(&self.key);
                }
            }
            scope.pending.is_empty()
        };
        if drained {
            self.barrier.drained.notify_waiters();
        }
    }
}

#[cfg(test)]
#[path = "approval_response_barrier_test.rs"]
mod tests;
