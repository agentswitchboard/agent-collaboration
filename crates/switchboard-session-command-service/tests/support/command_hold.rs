use std::sync::atomic::{AtomicBool, Ordering};

/// One agent call held in flight until the test releases it.
#[derive(Default)]
pub struct CallHold {
    held: AtomicBool,
    released: tokio::sync::Notify,
}

impl CallHold {
    /// Whether the held call has arrived and is waiting.
    pub fn is_held(&self) -> bool {
        self.held.load(Ordering::SeqCst)
    }

    /// Lets the held call answer.
    pub fn release(&self) {
        self.released.notify_one();
    }

    /// Waits, without any clock, until the held call has arrived.
    pub async fn arrived(&self) {
        while !self.is_held() {
            tokio::task::yield_now().await;
        }
    }

    pub(super) async fn hold(&self) {
        self.held.store(true, Ordering::SeqCst);
        self.released.notified().await;
    }
}
