//! Test support: holds prepared replies at the release barrier, so a test can revoke between a
//! reply's preparation and its release deterministically.

use tokio::sync::{OwnedRwLockWriteGuard, RwLock, watch};

/// While a test holds this, every release waits at the barrier.
pub struct ReleaseHold {
    lock: std::sync::Arc<RwLock<()>>,
    waiting: watch::Sender<usize>,
}

impl Default for ReleaseHold {
    fn default() -> Self {
        Self {
            lock: std::sync::Arc::new(RwLock::new(())),
            waiting: watch::channel(0).0,
        }
    }
}

/// Releases stay held until this drops.
pub struct HeldReleases {
    _guard: OwnedRwLockWriteGuard<()>,
}

impl ReleaseHold {
    /// Holds every later release until the returned guard drops.
    pub async fn hold(&self) -> HeldReleases {
        HeldReleases {
            _guard: std::sync::Arc::clone(&self.lock).write_owned().await,
        }
    }

    /// How many prepared replies are waiting at the barrier now.
    #[must_use]
    pub fn waiting(&self) -> usize {
        *self.waiting.borrow()
    }

    /// Waits until at least `count` prepared replies are waiting at the barrier.
    pub async fn until_waiting(&self, count: usize) {
        let mut waiting = self.waiting.subscribe();
        let _closed = waiting.wait_for(|waiting| *waiting >= count).await;
    }

    pub(crate) async fn pass(&self) -> tokio::sync::RwLockReadGuard<'_, ()> {
        self.waiting.send_modify(|waiting| *waiting += 1);
        let guard = self.lock.read().await;
        self.waiting
            .send_modify(|waiting| *waiting = waiting.saturating_sub(1));
        guard
    }
}
