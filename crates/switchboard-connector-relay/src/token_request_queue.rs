//! Sign-in counts requests per enrollment, so this Mac's sessions share one queue. A request
//! waits for its turn and is never refused.

use router_clock::{ClockInstant, RuntimeClock};
use std::{collections::VecDeque, sync::Arc, time::Duration};
use tokio::sync::Mutex;

pub(crate) const REQUESTS_PER_WINDOW: usize = 20;
pub(crate) const WINDOW: Duration = Duration::from_secs(60);

pub(crate) struct TokenRequestQueue {
    clock: Arc<dyn RuntimeClock>,
    /// The starts of the last window. The lock is held while waiting, so turns come in order.
    starts: Mutex<VecDeque<ClockInstant>>,
}

impl TokenRequestQueue {
    pub(crate) fn new(clock: Arc<dyn RuntimeClock>) -> Self {
        Self {
            clock,
            starts: Mutex::default(),
        }
    }

    /// Waits for a place in the window and takes it. A caller that leaves takes none.
    pub(crate) async fn turn(&self) {
        let mut starts = self.starts.lock().await;
        if starts.len() >= REQUESTS_PER_WINDOW
            && let Some(oldest) = starts.front().copied()
        {
            self.clock.sleep_until(oldest.after(WINDOW)).await;
            starts.pop_front();
        }
        starts.push_back(self.clock.monotonic_now());
    }
}

#[cfg(test)]
#[path = "token_request_queue_test.rs"]
mod tests;
