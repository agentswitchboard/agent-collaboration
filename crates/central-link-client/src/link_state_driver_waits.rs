//! Driver-wait support: what the client knows of its heartbeat, for a socket owner that
//! publishes when it waits on time alone.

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
}
