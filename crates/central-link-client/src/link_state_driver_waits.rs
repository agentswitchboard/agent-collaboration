//! Driver-wait support: what the client knows of its own work in flight, for a socket owner
//! that publishes when it waits on time alone.

use super::{ConnectionState, Heartbeat, LinkClient};

impl LinkClient {
    /// Whether a heartbeat of the welcomed connection is being written or waits for its
    /// pong: its owner is not waiting on time alone until the pong has arrived.
    #[must_use]
    pub fn heartbeat_unanswered(&self) -> bool {
        matches!(
            &self.state,
            ConnectionState::Welcomed { heartbeat, .. }
                if !matches!(heartbeat, Heartbeat::IdleUntil(_))
        )
    }

    /// Whether a request, a call or a receipt batch this client sent still waits for
    /// Central's answer.
    #[must_use]
    pub fn calls_unanswered(&self) -> bool {
        self.pending.next_deadline().is_some() || self.pending_receipts.is_some()
    }
}
